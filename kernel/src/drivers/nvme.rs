//! Polled PCI NVMe for the first directly visible NVM namespace.

use super::{
    block::{self, BlockDeviceInfo, BlockError, DmaPage},
    pci::{self, PciBar, PciDevice},
};
use crate::{
    clock::{self, Deadline},
    memory::{
        pmm::{get_pmm, PhysicalAddress},
        vmm,
    },
    sync::SpinLock,
};
use core::{
    ptr::{copy_nonoverlapping, read_volatile, write_bytes, write_volatile},
    sync::atomic::{fence, Ordering},
};

const NAME: &str = "nvme0n1";
const PAGE_SIZE: usize = 4096;
const DMA_PAGES: usize = 5;
const DATA_PAGE: usize = 4;
const QUEUE_DEPTH: u16 = 16;
const COMMAND_TIMEOUT_MS: u64 = 5000;
const STALLED_CLOCK_POLL_LIMIT: usize = 10_000_000;

const PCI_IO: u16 = 1;
const PCI_MEMORY: u16 = 1 << 1;
const PCI_BUS_MASTER: u16 = 1 << 2;
const PCI_INTX_DISABLE: u16 = 1 << 10;

const CAP: usize = 0x00;
const INTMS: usize = 0x0c;
const CC: usize = 0x14;
const CSTS: usize = 0x1c;
const AQA: usize = 0x24;
const ASQ: usize = 0x28;
const ACQ: usize = 0x30;
const CRTO: usize = 0x68;
// Only fixed, specification-mandated registers are used to stop the
// inherited controller before observing its complete resource aperture.
const REGISTER_HEADER_BYTES: usize = 0x100;
const DOORBELLS: usize = 0x1000;
const MAX_REGISTERS: usize = DOORBELLS + 3 * (4 << 15) + 4;
const CAP_CSS_NVM: u64 = 1 << 37;
const CAP_CRWMS: u64 = 1 << 59;
const CC_ENABLE: u32 = 1;
const CC_SHUTDOWN_MASK: u32 = 3 << 14;
const CC_NVM_QUEUE_SIZES: u32 = (6 << 16) | (4 << 20);
const CSTS_READY: u32 = 1;
const CSTS_FATAL: u32 = 1 << 1;

const ADMIN_CREATE_IO_SQ: u8 = 0x01;
const ADMIN_CREATE_IO_CQ: u8 = 0x05;
const ADMIN_IDENTIFY: u8 = 0x06;
const ADMIN_SET_FEATURES: u8 = 0x09;
const FEATURE_NUMBER_OF_QUEUES: u32 = 0x07;
const CNS_NAMESPACE: u32 = 0;
const CNS_CONTROLLER: u32 = 1;
const CNS_ACTIVE_NAMESPACES: u32 = 2;
const IO_WRITE: u8 = 0x01;
const IO_READ: u8 = 0x02;
const IO_FORCE_UNIT_ACCESS: u32 = 1 << 30;

static CONTROLLER: SpinLock<Option<Controller>> = SpinLock::new(None);

#[derive(Clone, Copy)]
enum Error {
    Unsupported,
    NoDma,
    NotReady,
    ResetTimeout,
    CompletionTimeout,
    InvalidCompletion,
    CommandStatus(u16),
    NoNamespace,
}

impl Error {
    fn description(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported controller configuration",
            Self::NoDma => "cannot allocate DMA buffers",
            Self::NotReady => "controller unavailable",
            Self::ResetTimeout => "controller ready transition timed out",
            Self::CompletionTimeout => "command completion timed out",
            Self::InvalidCompletion => "completion does not identify the submitted command",
            Self::CommandStatus(_) => "controller rejected the command",
            Self::NoNamespace => "no namespace with supported data geometry",
        }
    }
}

pub fn init() {
    let mut controller = CONTROLLER.lock();
    if controller.is_some() {
        return;
    }
    pci::for_each_device(|device| {
        if controller.is_some()
            || (device.class_code, device.subclass, device.prog_if) != (0x01, 0x08, 0x02)
        {
            return;
        }
        match Controller::probe(device) {
            Ok(found) => *controller = Some(found),
            Err(error) => {
                crate::serial::write_record(|w| {
                    let _ = write!(
                        w,
                        "[NVME] {:02x}:{:02x}.{}: {}",
                        device.bus,
                        device.device,
                        device.function,
                        error.description()
                    );
                    if let Error::CommandStatus(status) = error {
                        let _ = write!(w, " status={status:#x}");
                    }
                    let _ = w.write_str("\r\n");
                });
            }
        }
    });
    let Some(device) = controller.as_ref() else {
        return;
    };
    let namespace = device.namespace;
    let pci = device.registers.device;
    drop(controller);
    block::register_device_with_write_barrier(
        BlockDeviceInfo {
            name: NAME,
            driver: "nvme",
            block_size: namespace.block_size,
            blocks: namespace.blocks,
            readonly: namespace.readonly,
        },
        read_blocks,
        write_blocks,
        // Every submitted write carries FUA; no second command is needed.
        if namespace.readonly { block::WriteBarrier::Unknown } else { block::WriteBarrier::OnWrite },
    );
    crate::serial::write_record(|w| {
        let _ = write!(
            w,
            "[NVME] registered {NAME} pci={:02x}:{:02x}.{} nsid={} blocks={} block_size={} readonly={}\r\n",
            pci.bus, pci.device, pci.function, namespace.id, namespace.blocks,
            namespace.block_size, namespace.readonly
        );
    });
}

struct WaitBudget {
    deadline: Deadline,
    last_clock: u64,
    polls: usize,
}

impl WaitBudget {
    fn new(ms: u64) -> Self {
        // Either HPET or timer interrupts can advance the monotonic clock.
        // Bound the poll even if the clock stalls during controller bring-up.
        Self {
            deadline: Deadline::after_ms(ms),
            last_clock: clock::monotonic_ns(),
            polls: 0,
        }
    }

    fn expired(&mut self) -> bool {
        self.polls += 1;
        if self.polls % 64 != 0 {
            return false;
        }
        let now = clock::monotonic_ns();
        if now != self.last_clock {
            self.last_clock = now;
            self.polls = 0;
        }
        self.deadline.expired() || self.polls >= STALLED_CLOCK_POLL_LIMIT
    }
}

struct Registers {
    device: PciDevice,
    base: usize,
    length: usize,
    restore_command: u16,
    stride: usize,
    depth: u16,
    reset_ms: u64,
}

impl Registers {
    fn claim(device: PciDevice) -> Result<Self, Error> {
        // The firmware-owned message interrupt modes must be quiescent before
        // this polled path can touch INTMS/CC. Never route arbitrary MSI writes.
        if !pci::message_interrupts_disabled(device) {
            return Err(Error::Unsupported);
        }
        let assigned = pci::read_assigned_memory_bar(device, 0).ok_or(Error::Unsupported)?;
        let physical = match assigned {
            PciBar::Memory32(addr) => addr as usize,
            PciBar::Memory64(addr) => usize::try_from(addr).map_err(|_| Error::Unsupported)?,
            _ => return Err(Error::Unsupported),
        };
        if physical & (PAGE_SIZE - 1) != 0
            || physical.checked_add(REGISTER_HEADER_BYTES).is_none_or(|end| end > 1 << 52)
        {
            return Err(Error::Unsupported);
        }
        let command = pci::command(device);
        if command == u16::MAX || command & (PCI_MEMORY | PCI_BUS_MASTER) == PCI_BUS_MASTER {
            return Err(Error::NotReady);
        }
        let base = vmm::map_mmio_region(physical, REGISTER_HEADER_BYTES).ok_or(Error::Unsupported)?;
        let mut registers = Self {
            device,
            base,
            length: REGISTER_HEADER_BYTES,
            restore_command: command,
            stride: 0,
            depth: 0,
            reset_ms: 0,
        };
        if !pci::set_command_checked(device, command | PCI_MEMORY | PCI_INTX_DISABLE) {
            return Err(Error::NotReady);
        }
        let cap = registers.capabilities();
        if cap == u64::MAX || cap & CAP_CSS_NVM == 0 || (cap >> 48) & 0xf != 0 {
            return Err(Error::Unsupported);
        }
        registers.depth = ((cap & 0xffff) + 1).min(u64::from(QUEUE_DEPTH)) as u16;
        registers.stride = 4 << ((cap >> 32) & 0xf);
        if registers.depth < 2 { return Err(Error::Unsupported); }
        registers.reset_ms = registers.ready_timeout(cap)?;

        // Once taking ownership of CC, always keep inherited mastering and
        // potentially invalid address decodes off on failure/drop.
        registers.restore_command = (command | PCI_INTX_DISABLE) & !(PCI_IO | PCI_MEMORY | PCI_BUS_MASTER);
        registers.write(INTMS, u32::MAX);
        let stopped = registers.stop();
        let bus_disabled = registers.disable_bus_master();
        if !stopped || !bus_disabled {
            return Err(Error::ResetTimeout);
        }
        // Only now, after verified CC.EN=0/CSTS.RDY=0 and PCI BME=0, probe.
        let info = pci::probe_quiesced_memory_bar(device, 0, assigned).ok_or(Error::Unsupported)?;
        let length = DOORBELLS + 3 * registers.stride + 4;
        if length > MAX_REGISTERS || info.size < length as u64
            || physical.checked_add(length).is_none_or(|end| end > 1 << 52)
        {
            return Err(Error::Unsupported);
        }
        let full = vmm::map_mmio_region(physical, length).ok_or(Error::Unsupported)?;
        if !vmm::unmap_mmio_region(registers.base, registers.length) {
            let _ = vmm::unmap_mmio_region(full, length);
            return Err(Error::Unsupported);
        }
        registers.base = full;
        registers.length = length;
        let new_cap = registers.capabilities();
        // CAP.TO may be changed by stopping the controller, but queue/stride
        // and NVM/page-size capabilities used for address arithmetic may not.
        if new_cap & !(0xff << 24) != cap & !(0xff << 24) || new_cap == u64::MAX {
            return Err(Error::Unsupported);
        }
        registers.reset_ms = registers.ready_timeout(new_cap)?;
        if !registers.clear_queue_addresses() {
            return Err(Error::NotReady);
        }
        crate::serial::write_record(|w| {
            let _ = write!(w, "[NVME] verified BAR bytes={} inherited master={}; stopped, master-off and admin pointers clear\r\n",
                info.size, if command & PCI_BUS_MASTER != 0 { "on" } else { "off" });
        });
        Ok(registers)
    }

    fn read(&self, offset: usize) -> u32 {
        debug_assert!(offset + 4 <= self.length);
        unsafe { read_volatile((self.base + offset) as *const u32) }
    }

    fn write(&self, offset: usize, value: u32) {
        debug_assert!(offset + 4 <= self.length);
        unsafe { write_volatile((self.base + offset) as *mut u32, value) }
    }

    fn write_address(&self, offset: usize, address: u64) {
        self.write(offset, address as u32);
        self.write(offset + 4, (address >> 32) as u32);
    }

    fn capabilities(&self) -> u64 {
        u64::from(self.read(CAP)) | (u64::from(self.read(CAP + 4)) << 32)
    }

    fn ready_timeout(&self, cap: u64) -> Result<u64, Error> {
        if cap == u64::MAX {
            return Err(Error::NotReady);
        }
        let mut units = (cap >> 24) & 0xff;
        if cap & CAP_CRWMS != 0 {
            let crto = self.read(CRTO);
            if crto == u32::MAX {
                return Err(Error::NotReady);
            }
            units = units.max(u64::from(crto & 0xffff));
        }
        Ok((units + 1) * 500)
    }

    fn ring(&self, queue: u16, completion: bool, index: u16) {
        let doorbell = 2 * usize::from(queue) + usize::from(completion);
        self.write(DOORBELLS + doorbell * self.stride, u32::from(index));
    }

    fn wait_ready(&self, ready: bool) -> Result<(), Error> {
        let mut budget = WaitBudget::new(self.reset_ms);
        loop {
            let status = self.read(CSTS);
            if status == u32::MAX || (ready && status & CSTS_FATAL != 0) {
                return Err(Error::NotReady);
            }
            if (status & CSTS_READY != 0) == ready {
                return Ok(());
            }
            if budget.expired() {
                return Err(Error::ResetTimeout);
            }
            core::hint::spin_loop();
        }
    }

    fn stop(&self) -> bool {
        let cc = self.read(CC);
        if cc == u32::MAX { return false; }
        self.write(CC, cc & !(CC_ENABLE | CC_SHUTDOWN_MASK));
        self.wait_ready(false).is_ok() && self.read(CC) & CC_ENABLE == 0
    }

    fn disable_bus_master(&self) -> bool {
        let command = pci::command(self.device);
        command != u16::MAX && pci::set_command_checked(self.device, command & !PCI_BUS_MASTER)
    }

    fn controller_stopped(&self) -> bool {
        self.read(CC) & CC_ENABLE == 0 && self.read(CSTS) & CSTS_READY == 0
    }

    fn clear_queue_addresses(&self) -> bool {
        // ASQ/ACQ are writable only with CC.EN=0. Require both the observed
        // controller stop and PCI command readback before reclaiming memory.
        let command = pci::command(self.device);
        if command == u16::MAX || command & PCI_BUS_MASTER != 0 || !self.controller_stopped() {
            return false;
        }
        self.write(AQA, 0);
        self.write_address(ASQ, 0);
        self.write_address(ACQ, 0);
        fence(Ordering::SeqCst);
        self.controller_stopped() && [AQA, ASQ, ASQ + 4, ACQ, ACQ + 4].iter().all(|&offset| self.read(offset) == 0)
    }
}

impl Drop for Registers {
    fn drop(&mut self) {
        if !pci::set_command_checked(self.device, self.restore_command) {
            crate::serial_write("[NVME] PCI command cleanup unconfirmed\r\n");
        }
        let _ = vmm::unmap_mmio_region(self.base, self.length);
    }
}

struct Dma {
    physical: PhysicalAddress,
    virtual_base: usize,
    published: bool,
}

impl Dma {
    fn allocate() -> Option<Self> {
        let physical = get_pmm()?.alloc_contiguous(DMA_PAGES)?;
        let virtual_base = vmm::phys_to_virt(physical.as_usize());
        unsafe { write_bytes(virtual_base as *mut u8, 0, DMA_PAGES * PAGE_SIZE) };
        Some(Self {
            physical,
            virtual_base,
            published: false,
        })
    }

    fn page(&self, index: usize) -> DmaPage {
        let offset = index * PAGE_SIZE;
        DmaPage {
            phys: (self.physical.as_usize() + offset) as u64,
            virt: self.virtual_base + offset,
        }
    }
}

impl Drop for Dma {
    fn drop(&mut self) {
        if !self.published {
            if let Some(pmm) = get_pmm() {
                pmm.free_contiguous(self.physical, DMA_PAGES);
            }
        }
        // Pages still reachable by the controller stay reserved.
    }
}

#[repr(C)]
struct Command {
    dwords: [u32; 16],
}

impl Command {
    fn new(opcode: u8, nsid: u32, prp1: u64) -> Self {
        let mut dwords = [0; 16];
        dwords[0] = u32::from(opcode);
        dwords[1] = nsid;
        dwords[6] = prp1 as u32;
        dwords[7] = (prp1 >> 32) as u32;
        Self { dwords }
    }

    fn args(mut self, cdw10: u32, cdw11: u32, cdw12: u32) -> Self {
        self.dwords[10] = cdw10;
        self.dwords[11] = cdw11;
        self.dwords[12] = cdw12;
        self
    }
}

#[repr(C)]
struct Completion {
    result: [u32; 2],
    sq_head: u16,
    sq_id: u16,
    cid: u16,
    status: u16,
}

struct Queue {
    id: u16,
    depth: u16,
    sq: DmaPage,
    cq: DmaPage,
    sq_tail: u16,
    cq_head: u16,
    phase: bool,
    next_cid: u16,
}

impl Queue {
    fn new(id: u16, depth: u16, sq: DmaPage, cq: DmaPage) -> Self {
        Self {
            id,
            depth,
            sq,
            cq,
            sq_tail: 0,
            cq_head: 0,
            phase: true,
            next_cid: 0,
        }
    }

    // One outstanding command per SQ and CQ. Both remain private to the block driver.
    fn submit(&mut self, regs: &Registers, mut command: Command) -> Result<(), Error> {
        let cid = self.next_cid;
        self.next_cid = cid.wrapping_add(1);
        command.dwords[0] |= u32::from(cid) << 16;
        unsafe {
            write_volatile(
                (self.sq.virt as *mut Command).add(self.sq_tail.into()),
                command,
            )
        };
        self.sq_tail = (self.sq_tail + 1) % self.depth;
        fence(Ordering::SeqCst);
        regs.ring(self.id, false, self.sq_tail);

        let slot = unsafe { (self.cq.virt as *const Completion).add(self.cq_head.into()) };
        let status_ptr = unsafe { core::ptr::addr_of!((*slot).status) };
        let mut budget = WaitBudget::new(COMMAND_TIMEOUT_MS);
        loop {
            let csts = regs.read(CSTS);
            if csts & (CSTS_FATAL | CSTS_READY) != CSTS_READY {
                return Err(Error::NotReady);
            }
            let status = unsafe { read_volatile(status_ptr) };
            if status & 1 == u16::from(self.phase) {
                fence(Ordering::Acquire);
                let completion = unsafe { read_volatile(slot) };
                if completion.cid != cid
                    || completion.sq_id != self.id
                    || completion.sq_head != self.sq_tail
                    || completion.status != status
                {
                    return Err(Error::InvalidCompletion);
                }
                self.cq_head = (self.cq_head + 1) % self.depth;
                if self.cq_head == 0 {
                    self.phase = !self.phase;
                }
                regs.ring(self.id, true, self.cq_head);
                return if status >> 1 == 0 {
                    Ok(())
                } else {
                    Err(Error::CommandStatus(status >> 1))
                };
            }
            if budget.expired() {
                return Err(Error::CompletionTimeout);
            }
            core::hint::spin_loop();
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Namespace {
    id: u32,
    blocks: u64,
    block_size: usize,
    readonly: bool,
}

impl Namespace {
    fn parse(id: u32, data: &[u8; PAGE_SIZE]) -> Option<Self> {
        let blocks = u64::from_le_bytes(data[..8].try_into().ok()?);
        let capacity = u64::from_le_bytes(data[8..16].try_into().ok()?);
        let flbas = data[26];
        let format = usize::from((flbas & 0x0f) | ((flbas & 0x60) >> 1));
        let max_format = usize::from(data[25]);
        if capacity == 0 || capacity > blocks || format > max_format || data[29] & 0x7 != 0 {
            return None;
        }
        let lba_format = &data[128 + format * 4..][..4];
        if lba_format[..2] != [0, 0] {
            return None;
        }
        let block_size = match lba_format[2] {
            9 => 512,
            12 => 4096,
            _ => return None,
        };
        blocks.checked_mul(block_size as u64)?;
        Some(Self {
            id,
            blocks,
            block_size,
            readonly: data[99] & 1 != 0,
        })
    }
}

struct Controller {
    registers: Registers,
    dma: Dma,
    admin: Queue,
    io: Queue,
    namespace: Namespace,
}

impl Controller {
    fn probe(device: PciDevice) -> Result<Self, Error> {
        let registers = Registers::claim(device)?;
        let dma = Dma::allocate().ok_or(Error::NoDma)?;
        let admin = Queue::new(0, registers.depth, dma.page(0), dma.page(1));
        let io = Queue::new(1, registers.depth, dma.page(2), dma.page(3));
        let mut controller = Self {
            registers,
            dma,
            admin,
            io,
            namespace: Namespace::default(),
        };
        controller.start()?;
        Ok(controller)
    }

    fn start(&mut self) -> Result<(), Error> {
        let regs = &mut self.registers;
        let depth = u32::from(regs.depth - 1);
        // Mark backing reachable before the first queue pointer write, even if
        // a later capability, PCI command or enable readback fails.
        self.dma.published = true;
        regs.write(AQA, depth | (depth << 16));
        regs.write_address(ASQ, self.admin.sq.phys);
        regs.write_address(ACQ, self.admin.cq.phys);
        let read_address = |offset| u64::from(regs.read(offset)) | (u64::from(regs.read(offset + 4)) << 32);
        if regs.read(AQA) != depth | (depth << 16) || read_address(ASQ) != self.admin.sq.phys
            || read_address(ACQ) != self.admin.cq.phys
        {
            return Err(Error::NotReady);
        }
        regs.write(CC, CC_NVM_QUEUE_SIZES);
        // The controller may update CAP.TO after CC is configured.
        regs.reset_ms = regs.ready_timeout(regs.capabilities())?;
        fence(Ordering::SeqCst);
        let command = pci::command(regs.device);
        if command == u16::MAX
            || !pci::set_command_checked(regs.device, command | PCI_MEMORY | PCI_BUS_MASTER | PCI_INTX_DISABLE)
        {
            return Err(Error::NotReady);
        }
        regs.write(CC, CC_NVM_QUEUE_SIZES | CC_ENABLE);
        regs.wait_ready(true)?;

        self.namespace = self.discover_namespace()?;
        let regs = &self.registers;
        self.admin.submit(
            regs,
            Command::new(ADMIN_SET_FEATURES, 0, 0).args(FEATURE_NUMBER_OF_QUEUES, 0, 0),
        )?;
        const PHYSICALLY_CONTIGUOUS: u32 = 1;
        let size_and_id = (depth << 16) | u32::from(self.io.id);
        let completion_queue = u32::from(self.io.id) << 16;
        self.admin.submit(
            regs,
            Command::new(ADMIN_CREATE_IO_CQ, 0, self.io.cq.phys).args(
                size_and_id,
                PHYSICALLY_CONTIGUOUS,
                0,
            ),
        )?;
        self.admin.submit(
            regs,
            Command::new(ADMIN_CREATE_IO_SQ, 0, self.io.sq.phys).args(
                size_and_id,
                completion_queue | PHYSICALLY_CONTIGUOUS,
                0,
            ),
        )?;
        Ok(())
    }

    fn identify(&mut self, nsid: u32, cns: u32, data: &mut [u8; PAGE_SIZE]) -> Result<(), Error> {
        let dma = self.dma.page(DATA_PAGE);
        unsafe { write_bytes(dma.virt as *mut u8, 0, PAGE_SIZE) };
        self.admin.submit(
            &self.registers,
            Command::new(ADMIN_IDENTIFY, nsid, dma.phys).args(cns, 0, 0),
        )?;
        unsafe { copy_nonoverlapping(dma.virt as *const u8, data.as_mut_ptr(), PAGE_SIZE) };
        Ok(())
    }

    fn discover_namespace(&mut self) -> Result<Namespace, Error> {
        let mut data = [0; PAGE_SIZE];
        self.identify(0, CNS_CONTROLLER, &mut data)?;
        let supports_size = |field: u8, size: u8| field & 0x0f <= size && field >> 4 >= size;
        if !supports_size(data[512], 6) || !supports_size(data[513], 4) {
            return Err(Error::Unsupported);
        }
        self.identify(0, CNS_ACTIVE_NAMESPACES, &mut data)?;
        let mut ids = [0; PAGE_SIZE / 4];
        for (id, bytes) in ids.iter_mut().zip(data.chunks_exact(4)) {
            *id = u32::from_le_bytes(bytes.try_into().unwrap());
        }
        for id in ids.into_iter().take_while(|&id| id != 0) {
            if id == u32::MAX {
                return Err(Error::NoNamespace);
            }
            self.identify(id, CNS_NAMESPACE, &mut data)?;
            if let Some(namespace) = Namespace::parse(id, &data) {
                return Ok(namespace);
            }
        }
        Err(Error::NoNamespace)
    }

    fn transfer(
        &mut self,
        lba: u64,
        buffer: &mut Transfer<'_>,
        length: usize,
    ) -> Result<(), Error> {
        let dma = self.dma.page(DATA_PAGE);
        let block_size = self.namespace.block_size;
        for offset in (0..length).step_by(PAGE_SIZE) {
            let bytes = (length - offset).min(PAGE_SIZE);
            let lba = lba + (offset / block_size) as u64;
            let block_count = (bytes / block_size - 1) as u32;
            let (opcode, flags) = match buffer {
                Transfer::Read(_) => (IO_READ, 0),
                Transfer::Write(data) => {
                    unsafe {
                        copy_nonoverlapping(data[offset..].as_ptr(), dma.virt as *mut u8, bytes)
                    };
                    // This path acknowledges each write with FUA, including
                    // callers that never request an explicit block barrier.
                    (IO_WRITE, IO_FORCE_UNIT_ACCESS)
                }
            };
            self.io.submit(
                &self.registers,
                Command::new(opcode, self.namespace.id, dma.phys).args(
                    lba as u32,
                    (lba >> 32) as u32,
                    flags | block_count,
                ),
            )?;
            if let Transfer::Read(data) = buffer {
                unsafe {
                    copy_nonoverlapping(dma.virt as *const u8, data[offset..].as_mut_ptr(), bytes)
                };
            }
        }
        Ok(())
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        if self.dma.published {
            let stopped = self.registers.stop();
            let bus_disabled = self.registers.disable_bus_master();
            if stopped && bus_disabled && self.registers.clear_queue_addresses() {
                self.dma.published = false;
                crate::serial_write("[NVME] controller stopped; DMA retired\r\n");
            } else {
                crate::serial_write("[NVME] DMA retained after unconfirmed stop or queue clear\r\n");
            }
        }
    }
}

enum Transfer<'a> {
    Read(&'a mut [u8]),
    Write(&'a [u8]),
}

fn read_blocks(lba: u64, buffer: &mut [u8]) -> Result<usize, BlockError> {
    transfer_blocks(lba, Transfer::Read(buffer))
}

fn write_blocks(lba: u64, buffer: &[u8]) -> Result<usize, BlockError> {
    transfer_blocks(lba, Transfer::Write(buffer))
}

fn transfer_blocks(lba: u64, mut buffer: Transfer<'_>) -> Result<usize, BlockError> {
    let mut controller = CONTROLLER.lock();
    let device = controller.as_mut().ok_or(BlockError::Io)?;
    let length = match &buffer {
        Transfer::Read(data) => data.len(),
        Transfer::Write(data) => data.len(),
    };
    let ns = device.namespace;
    if length == 0 || length % ns.block_size != 0 {
        return Err(BlockError::BufferTooSmall);
    }
    let blocks = (length / ns.block_size) as u64;
    if lba.checked_add(blocks).is_none_or(|end| end > ns.blocks) {
        return Err(BlockError::OutOfRange);
    }
    match device.transfer(lba, &mut buffer, length) {
        Ok(()) => Ok(length),
        Err(Error::CommandStatus(_)) => Err(BlockError::Io),
        Err(error) => {
            crate::serial::write_record(|w| {
                let _ = write!(w, "[NVME] {NAME} offline: {}\r\n", error.description());
            });
            let offline = controller.take();
            drop(controller);
            drop(offline);
            Err(BlockError::Io)
        }
    }
}
