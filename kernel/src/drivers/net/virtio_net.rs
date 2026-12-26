//! Polled VirtIO-net with transitional I/O or bounded modern PCI_CFG transport.

use super::dma::DmaRegion;
use super::packet::{Hardware, StartError};
use super::receive::RxQueue;
use super::rings::{Counters, Error};
use crate::clock::monotonic_ns;
use crate::virtio_split_ring::{before_notify, Layout, Memory, DESC_BYTES};
use crate::drivers::pci::{self, PciDevice};
use crate::hal::{hal_inb, hal_inl, hal_inw, hal_outb, hal_outl, hal_outw};
use core::ptr::{copy_nonoverlapping, read_volatile, write_bytes, write_volatile};
use core::sync::atomic::{fence, Ordering};
use dunit_packet_abi::{MAX_FRAME_LEN, MAX_RECORDS, MIN_FRAME_LEN};
#[path = "virtio_net/modern.rs"]
mod modern;
use modern::ModernNet;

const PCI_IO_ENABLE: u16 = 1;
const PCI_MEMORY_ENABLE: u16 = 1 << 1;
const PCI_BUS_MASTER: u16 = 1 << 2;
const PCI_INTX_DISABLE: u16 = 1 << 10;
const PORT_BYTES: u32 = 28;
const MIN_IO_BAR_ALIGNMENT: u32 = 32; // power-of-two aperture covering the required legacy layout

const DEVICE_FEATURES: u16 = 0;
const GUEST_FEATURES: u16 = 4;
const QUEUE_PFN: u16 = 8;
const QUEUE_SIZE: u16 = 12;
const QUEUE_SELECT: u16 = 14;
const QUEUE_NOTIFY: u16 = 16;
const DEVICE_STATUS: u16 = 18;
const ISR_STATUS: u16 = 19;
const CONFIG_MAC: u16 = 20;
const CONFIG_LINK: u16 = 26;

const ACKNOWLEDGE: u8 = 1;
const DRIVER: u8 = 2;
const DRIVER_OK: u8 = 4;
const NEEDS_RESET: u8 = 64;
const FAILED: u8 = 128;
const FEATURE_MAC: u32 = 1 << 5;
const FEATURE_STATUS: u32 = 1 << 16;

const RX_QUEUE: u16 = 0;
const TX_QUEUE: u16 = 1;
const PAGE_SIZE: usize = 4096;
const MAX_RING_SIZE: usize = 1024;
const DESC_NEXT: u16 = 1;
const DESC_WRITE: u16 = 2;
const AVAIL_NO_INTERRUPT: u16 = 1;
// Legacy virtio_net_hdr without MRG_RXBUF. Keep it in a separate descriptor
// because ANY_LAYOUT is not negotiated.
const LEGACY_HEADER_BYTES: usize = 10;
// VERSION_1 requires num_buffers even without MRG_RXBUF negotiation.
const MODERN_HEADER_BYTES: usize = 12;
const ETHERNET_HEADER_BYTES: usize = 14;
const RESET_TIMEOUT_NS: u64 = 100_000_000;
const RESET_POLLS: usize = 100_000;
const TX_TIMEOUT_NS: u64 = 1_000_000_000;

struct Ports {
    device: PciDevice,
    base: u16,
    restore_command: u16,
}

impl Ports {
    fn open(device: PciDevice) -> Result<Self, StartError> {
        if (
            device.vendor_id,
            device.device_id,
            device.class_code,
            device.subclass,
        ) != (0x1af4, 0x1000, 2, 0)
            || config(device, 0x08) as u8 != 0
            || !message_irqs_disabled(device)
        {
            return Err(StartError::Device);
        }
        // The known legacy common header (offsets 0..19) is mandatory, so
        // status/queue PFN may be used at the assigned I/O address before size
        // probing. No device-specific config is touched until size is checked.
        let base = pci::read_assigned_io_bar(device, 0).ok_or(StartError::Device)?;
        if base & (MIN_IO_BAR_ALIGNMENT - 1) != 0 || base > u32::from(u16::MAX) + 1 - PORT_BYTES {
            return Err(StartError::Device);
        }
        let command = pci::command(device);
        if command == u16::MAX || command & (PCI_IO_ENABLE | PCI_BUS_MASTER) == PCI_BUS_MASTER {
            return Err(StartError::Device);
        }
        let mut ports = Self { device, base: base as u16, restore_command: Self::off_command(command) };
        // Do not disable inherited mastering until reset has stopped the device.
        if !pci::set_command_checked(device, command | PCI_IO_ENABLE | PCI_INTX_DISABLE) {
            return Err(StartError::Quarantined);
        }
        if !ports.quiesce() { return Err(StartError::Quarantined); }
        // A failed probe may include unconfirmed BAR restoration. Do not
        // let a subsequent session claim a potentially relocated resource.
        let bar = pci::probe_quiesced_io_bar(device, 0, base).ok_or(StartError::Quarantined)?;
        if bar.size < u64::from(PORT_BYTES) { return Err(StartError::Device); }
        if ports.read8(DEVICE_STATUS) != 0 || !ports.queues_clear() {
            return Err(StartError::Quarantined);
        }
        ports.restore_command = command & !PCI_BUS_MASTER;
        crate::serial_write("[NET:virtio] inherited reset, BME off, PFNs clear; verified I/O BAR\r\n");
        Ok(ports)
    }

    fn off_command(command: u16) -> u16 {
        (command | PCI_INTX_DISABLE) & !(PCI_IO_ENABLE | PCI_MEMORY_ENABLE | PCI_BUS_MASTER)
    }

    fn read8(&self, offset: u16) -> u8 {
        unsafe { hal_inb(self.base + offset) }
    }

    fn read16(&self, offset: u16) -> u16 {
        unsafe { hal_inw(self.base + offset) }
    }

    fn read32(&self, offset: u16) -> u32 {
        unsafe { hal_inl(self.base + offset) }
    }

    fn write8(&self, offset: u16, value: u8) {
        unsafe { hal_outb(self.base + offset, value) }
    }

    fn write16(&self, offset: u16, value: u16) {
        unsafe { hal_outw(self.base + offset, value) }
    }

    fn write32(&self, offset: u16, value: u32) {
        unsafe { hal_outl(self.base + offset, value) }
    }

    fn mac(&self) -> Option<[u8; 6]> {
        let mac = core::array::from_fn(|byte| self.read8(CONFIG_MAC + byte as u16));
        (mac != [0; 6] && mac[0] & 1 == 0).then_some(mac)
    }

    fn link_up(&self, features: u32) -> bool {
        if features & FEATURE_STATUS == 0 {
            return true;
        }
        let status = self.read16(CONFIG_LINK);
        status != u16::MAX && status & 1 != 0
    }

    fn bus_master(&self, enabled: bool) -> bool {
        let command = pci::command(self.device);
        if command == u16::MAX {
            return false;
        }
        let master = if enabled { PCI_BUS_MASTER } else { 0 };
        pci::set_command_checked(self.device, (command & !PCI_BUS_MASTER) | master)
    }

    fn reset(&self) -> bool {
        self.write8(DEVICE_STATUS, 0);
        let deadline = monotonic_ns().saturating_add(RESET_TIMEOUT_NS);
        for _ in 0..RESET_POLLS {
            let status = self.read8(DEVICE_STATUS);
            if status == 0 {
                return true;
            }
            if status == u8::MAX || monotonic_ns() >= deadline {
                break;
            }
            core::hint::spin_loop();
        }
        false
    }

    fn select_queue(&self, index: u16) -> bool {
        self.write16(QUEUE_SELECT, index);
        self.read16(QUEUE_SELECT) == index
    }

    fn queues_clear(&self) -> bool {
        [RX_QUEUE, TX_QUEUE].iter().all(|&index| self.select_queue(index) && self.read32(QUEUE_PFN) == 0)
    }

    fn quiesce(&mut self) -> bool {
        let reset = self.reset();
        let stopped = self.bus_master(false);
        if reset && stopped && self.queues_clear() && self.read8(DEVICE_STATUS) == 0 {
            true
        } else {
            self.restore_command = Self::off_command(self.restore_command);
            false
        }
    }

    fn queue_size(&self, index: u16) -> Result<usize, StartError> {
        if !self.select_queue(index) { return Err(StartError::Device); }
        Ok(usize::from(self.read16(QUEUE_SIZE)))
    }

    fn install(&self, index: u16, queue: &Queue) -> bool {
        if !self.select_queue(index) || self.read32(QUEUE_PFN) != 0 { return false; }
        self.write32(QUEUE_PFN, queue.pfn);
        self.read32(QUEUE_PFN) == queue.pfn
    }

    fn notify(&self, index: u16) {
        before_notify();
        self.write16(QUEUE_NOTIFY, index);
    }
}

impl Drop for Ports {
    fn drop(&mut self) {
        if !pci::set_command_checked(self.device, self.restore_command) {
            crate::serial_write("[NET:virtio] PCI command cleanup unconfirmed\r\n");
        }
    }
}

fn config(device: PciDevice, offset: u8) -> u32 {
    pci::read_config(device.bus, device.device, device.function, offset)
}

// The legacy device config starts at offset 20 with MSI-X disabled. Refuse
// firmware-owned message IRQs rather than interpreting vector registers as MAC.
fn message_irqs_disabled(device: PciDevice) -> bool {
    let mut offset = device.capabilities.first_pointer;
    for _ in 0..48 {
        if offset == 0 {
            return true;
        }
        if offset < 0x40 || offset & 3 != 0 {
            return false;
        }
        let capability = config(device, offset);
        if capability == u32::MAX
            || (capability as u8 == 0x05 && capability & (1 << 16) != 0)
            || (capability as u8 == 0x11 && capability & (1 << 31) != 0)
        {
            return false;
        }
        offset = (capability >> 8) as u8;
    }
    offset == 0
}

pub(super) fn probe(device: PciDevice) -> Option<([u8; 6], bool)> {
    if device.device_id == 0x1041 { return ModernNet::open(device).ok()?.probe(); }
    let ports = Ports::open(device).ok()?;
    let features = ports.read32(DEVICE_FEATURES);
    if features == u32::MAX || features & FEATURE_MAC == 0 {
        return None;
    }
    Some((ports.mac()?, ports.link_up(features)))
}

/// Packet queues and their retirement are shared. Transport-specific register
/// operations stay below this boundary, as does each header's wire width.
enum Transport {
    Legacy(Ports),
    Modern(ModernNet),
}
impl Transport {
    fn open(dev: PciDevice) -> Result<Self, StartError> {
        if dev.device_id == 0x1041 { ModernNet::open(dev).map(Self::Modern) }
        else { Ports::open(dev).map(Self::Legacy) }
    }
    fn header_bytes(&self) -> usize {
        match self { Self::Legacy(_) => LEGACY_HEADER_BYTES, Self::Modern(_) => MODERN_HEADER_BYTES }
    }
    fn modern(&self) -> bool { matches!(self, Self::Modern(_)) }
    fn prepare(&mut self) -> Result<([u8;6], u32, usize, usize), StartError> {
        match self {
            Self::Modern(port) => port.prepare().ok_or(StartError::Device),
            Self::Legacy(port) => {
                port.write8(DEVICE_STATUS, ACKNOWLEDGE);
                if port.read8(DEVICE_STATUS) != ACKNOWLEDGE { return Err(StartError::Device); }
                port.write8(DEVICE_STATUS, ACKNOWLEDGE | DRIVER);
                if port.read8(DEVICE_STATUS) != ACKNOWLEDGE | DRIVER { return Err(StartError::Device); }
                let offered = port.read32(DEVICE_FEATURES);
                if offered == u32::MAX || offered & FEATURE_MAC == 0 { return Err(StartError::Device); }
                let features = offered & (FEATURE_MAC | FEATURE_STATUS);
                let mac = port.mac().ok_or(StartError::Device)?;
                port.write32(GUEST_FEATURES, features);
                if port.read32(GUEST_FEATURES) != features { return Err(StartError::Device); }
                Ok((mac,features,port.queue_size(RX_QUEUE)?,port.queue_size(TX_QUEUE)?))
            }
        }
    }
    fn install(&self, index:u16, queue:&Queue) -> bool {
        match self { Self::Legacy(p) => p.install(index, queue), Self::Modern(p) => p.install(index, queue) }
    }
    fn bus_master(&self, enabled:bool) -> bool {
        match self { Self::Legacy(p) => p.bus_master(enabled), Self::Modern(p) => p.bus_master(enabled) }
    }
    fn start_device(&self) -> bool {
        match self {
            Self::Legacy(p) => { p.write8(DEVICE_STATUS, ACKNOWLEDGE | DRIVER | DRIVER_OK); self.device_ready() }
            Self::Modern(p) => p.start_device(),
        }
    }
    fn device_ready(&self) -> bool {
        match self {
            Self::Legacy(p) => {
                p.read8(DEVICE_STATUS) & (ACKNOWLEDGE | DRIVER | DRIVER_OK | NEEDS_RESET | FAILED)
                    == ACKNOWLEDGE | DRIVER | DRIVER_OK
            }
            Self::Modern(p) => p.healthy(),
        }
    }
    fn notify(&self,index:u16) -> bool {
        match self {
            Self::Legacy(p) => { p.notify(index); true }
            Self::Modern(p) => { before_notify(); p.notify(index) }
        }
    }
    fn link_up(&self, features:u32) -> bool {
        match self { Self::Legacy(p) => p.link_up(features), Self::Modern(p) => p.link_up() }
    }
    fn ack_isr(&self) -> bool {
        match self { Self::Legacy(p) => { let _ = p.read8(ISR_STATUS); true }, Self::Modern(p) => p.ack_isr() }
    }
    fn quiesce(&mut self) -> bool {
        match self { Self::Legacy(p) => p.quiesce(), Self::Modern(p) => p.stop() }
    }
}

#[repr(C)]
struct Descriptor {
    address: u64,
    length: u32,
    flags: u16,
    next: u16,
}

const _: () = assert!(size_of::<Descriptor>() == DESC_BYTES);

struct RingLayout {
    ring: Layout,
    buffers: usize,
    slots: usize,
    header_bytes: usize,
    buffer_bytes: usize,
}

impl RingLayout {
    fn new(size: usize, header_bytes: usize) -> Option<Self> {
        if !(2..=MAX_RING_SIZE).contains(&size) {
            return None;
        }
        let ring = Layout::new(size)?;
        let buffers = ring.bytes().checked_next_multiple_of(16)?;
        let slots = (size / 2).min(MAX_RECORDS);
        if !matches!(header_bytes, LEGACY_HEADER_BYTES | MODERN_HEADER_BYTES) { return None; }
        Some(Self { ring, buffers, slots, header_bytes, buffer_bytes: header_bytes + MAX_FRAME_LEN })
    }
}

struct Queue {
    dma: DmaRegion,
    pfn: u32,
    layout: RingLayout,
    ring: Memory,
    avail_idx: u16,
    used_idx: u16,
    posted: [bool; MAX_RECORDS],
    in_flight: usize,
}

impl Queue {
    fn allocate(size: usize, header_bytes: usize) -> Result<Self, StartError> {
        let layout = RingLayout::new(size, header_bytes).ok_or(StartError::Device)?;
        let bytes = layout.buffers.checked_add(layout.slots.checked_mul(layout.buffer_bytes).ok_or(StartError::Device)?).ok_or(StartError::Device)?;
        let dma = DmaRegion::allocate_below(bytes, 1usize << 32).ok_or(StartError::NoMemory)?;
        let ring = layout.ring.memory(dma.virtual_address(), bytes).ok_or(StartError::Device)?;
        let pfn = (dma.physical() / PAGE_SIZE) as u32;
        if pfn == 0 {
            return Err(StartError::NoMemory);
        }
        unsafe {
            write_volatile(
                (dma.virtual_address() + layout.ring.avail()) as *mut u16,
                AVAIL_NO_INTERRUPT,
            )
        };
        Ok(Self {
            dma,
            pfn,
            layout,
            ring,
            avail_idx: 0,
            used_idx: 0,
            posted: [false; MAX_RECORDS],
            in_flight: 0,
        })
    }

    fn free_slot(&self) -> Option<usize> {
        self.posted[..self.layout.slots]
            .iter()
            .position(|&posted| !posted)
    }

    fn buffer_offset(&self, slot: usize) -> usize {
        self.layout.buffers + slot * self.layout.buffer_bytes
    }

    fn buffer_address(&self, slot: usize) -> usize {
        self.dma.virtual_address() + self.buffer_offset(slot)
    }

    fn post(&mut self, slot: usize, length: usize, receive: bool) -> Result<(), Error> {
        if slot >= self.layout.slots || self.posted[slot] || length > MAX_FRAME_LEN
            || self.layout.ring.pending(self.avail_idx, self.used_idx, self.in_flight) != Ok(self.in_flight)
        {
            return Err(Error::Completion);
        }
        let head = slot * 2;
        let address = (self.dma.physical() + self.buffer_offset(slot)) as u64;
        let flags = if receive { DESC_WRITE } else { 0 };
        let base = self.dma.virtual_address();
        let desc = base as *mut Descriptor;
        unsafe {
            write_volatile(
                desc.add(head),
                Descriptor {
                    address,
                    length: self.layout.header_bytes as u32,
                    flags: flags | DESC_NEXT,
                    next: (head + 1) as u16,
                },
            );
            write_volatile(
                desc.add(head + 1),
                Descriptor {
                    address: address + self.layout.header_bytes as u64,
                    length: length as u32,
                    flags,
                    next: 0,
                },
            );
            self.ring.publish(&mut self.avail_idx, self.used_idx, head as u16)
                .map_err(|_| Error::Completion)?;
        }
        self.posted[slot] = true;
        self.in_flight += 1;
        Ok(())
    }

    fn complete(&mut self, max_written: usize) -> Result<Option<(usize, usize)>, Error> {
        let Some(completion) = (unsafe { self.ring.completion(self.used_idx, self.in_flight) })
            .map_err(|_| Error::Completion)? else {
            return Ok(None);
        };
        let slot = completion.id as usize / 2;
        if completion.id & 1 != 0 || slot >= self.layout.slots || !self.posted[slot]
            || completion.length as usize > max_written
        {
            return Err(Error::Completion);
        }
        self.used_idx = self.used_idx.wrapping_add(1);
        self.posted[slot] = false;
        self.in_flight -= 1;
        Ok(Some((slot, completion.length as usize)))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DmaState {
    Active,
    Retired,
    Quarantined,
}

pub(super) struct Controller {
    ports: Transport,
    rx: Queue,
    tx: Queue,
    pending: RxQueue,
    mac: [u8; 6],
    features: u32,
    counters: Counters,
    tx_errors: u64,
    tx_deadline: u64,
    state: DmaState,
    failed: bool,
}

impl Controller {
    pub(super) fn start(device: PciDevice) -> Result<Self, StartError> {
        let mut ports = Transport::open(device)?;
        // Nothing reaches the device until queue pointers are installed. Even
        // a pre-publication negotiation/OOM failure resets and confirms the
        // transport again before another session may attempt to claim it.
        let prepared = (|| {
            let (mac, features, rx_size, tx_size) = ports.prepare()?;
            let header_bytes = ports.header_bytes();
            let mut rx = Queue::allocate(rx_size, header_bytes)?;
            let tx = Queue::allocate(tx_size, header_bytes)?;
            let pending = RxQueue::allocate(MAX_RECORDS).ok_or(StartError::NoMemory)?;
            for slot in 0..rx.layout.slots {
                rx.post(slot, MAX_FRAME_LEN, true).map_err(|_| StartError::Device)?;
            }
            Ok((rx, tx, pending, mac, features))
        })();
        let (mut rx, mut tx, pending, mac, features) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => return Err(if ports.quiesce() { error } else { StartError::Quarantined }),
        };

        rx.dma.publish();
        tx.dma.publish();
        let mut ctrl = Self {
            ports,
            rx,
            tx,
            pending,
            mac,
            features,
            counters: Counters::default(),
            tx_errors: 0,
            tx_deadline: 0,
            state: DmaState::Active,
            failed: false,
        };
        if !ctrl.ports.install(RX_QUEUE, &ctrl.rx)
            || !ctrl.ports.install(TX_QUEUE, &ctrl.tx)
            || !ctrl.ports.bus_master(true)
        {
            return Err(ctrl.start_error());
        }
        if !ctrl.ports.start_device() || !ctrl.ports.notify(RX_QUEUE) {
            return Err(ctrl.start_error());
        }
        if ctrl.ports.modern() {
            crate::serial_write("[NET:virtio] modern PCI_CFG; VERSION_1; two split queues; 12-byte headers\r\n");
        }
        Ok(ctrl)
    }

    fn device_ready(&self) -> bool { self.ports.device_ready() }

    fn fail_session(&mut self, reason: &str) {
        if !self.failed && self.ports.modern() {
            crate::serial_write("[NET:virtio] modern ");
            crate::serial_write(reason);
            crate::serial_write("; session failed, DMA retained\r\n");
        }
        self.failed = true;
        self.tx_errors += 1;
        let _ = self.ports.bus_master(false);
    }

    fn start_error(&mut self) -> StartError {
        if self.stop() {
            StartError::Device
        } else {
            StartError::Quarantined
        }
    }

    fn drain_rx(&mut self) -> Result<(), Error> {
        let mut completed = [0; MAX_RECORDS];
        let mut completed_count = 0;
        for _ in 0..self.rx.layout.slots {
            let Some((slot, written)) = self.rx.complete(self.rx.layout.buffer_bytes)? else {
                break;
            };
            let address = self.rx.buffer_address(slot);
            let length = written.saturating_sub(self.rx.layout.header_bytes);
            let valid = length >= ETHERNET_HEADER_BYTES
                && unsafe {
                    // A fragmented/offloaded packet would require negotiated features.
                    read_volatile(address as *const u8) & !2 == 0
                        && read_volatile((address + 1) as *const u8) == 0
                };
            if let Some(output) = self.pending.next_buffer().filter(|_| valid) {
                let padded = length.max(MIN_FRAME_LEN);
                unsafe {
                    copy_nonoverlapping(
                        (address + self.rx.layout.header_bytes) as *const u8,
                        output.as_mut_ptr(),
                        length,
                    );
                }
                output[length..padded].fill(0);
                self.pending.commit(padded);
                self.counters.rx_packets += 1;
                self.counters.rx_bytes += padded as u64;
            } else {
                self.counters.rx_dropped += 1;
            }
            completed[completed_count] = slot;
            completed_count += 1;
        }
        // Keep completed slots unposted while checking the visible used ring.
        // A repeated head then fails the ownership check in Queue::complete.
        for &slot in &completed[..completed_count] {
            self.rx.post(slot, MAX_FRAME_LEN, true)?;
        }
        if completed_count != 0 && !self.ports.notify(RX_QUEUE) { return Err(Error::Completion); }
        Ok(())
    }

    fn drain_tx(&mut self) -> Result<(), Error> {
        let mut progress = false;
        for _ in 0..self.tx.layout.slots {
            // All TX descriptors are device-readable, never writable; a
            // nonzero used length cannot be a legitimate completion.
            let Some(_) = self.tx.complete(0)? else { break };
            self.counters.tx_completed += 1;
            progress = true;
        }
        if self.tx.in_flight != 0 {
            let now = monotonic_ns();
            if progress {
                self.tx_deadline = now.saturating_add(TX_TIMEOUT_NS);
            } else if now >= self.tx_deadline {
                return Err(Error::Completion);
            }
        }
        Ok(())
    }
}

impl Hardware for Controller {
    fn mac(&self) -> [u8; 6] {
        self.mac
    }

    fn link_up(&mut self) -> bool {
        !self.failed && self.ports.link_up(self.features)
    }

    fn failed(&self) -> bool {
        self.failed
    }

    fn counters(&self) -> &Counters {
        &self.counters
    }

    fn rx_drops(&self) -> u64 {
        self.counters.rx_dropped
    }

    fn tx_errors(&self) -> u64 {
        self.tx_errors + self.counters.tx_full
    }

    fn tx_ready(&self) -> bool {
        !self.failed && self.tx.in_flight < self.tx.layout.slots
    }

    fn rx_frame(&self, index: usize) -> Option<&[u8]> {
        self.pending.get(index)
    }

    fn consume_rx(&mut self, count: usize) {
        self.pending.consume(count);
    }

    fn submit_packet(&mut self, frame: &[u8]) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Completion);
        }
        if !(MIN_FRAME_LEN..=MAX_FRAME_LEN).contains(&frame.len()) {
            return Err(Error::InvalidLength);
        }
        if !self.device_ready() {
            self.fail_session("transport ownership/config lost");
            return Err(Error::Completion);
        }
        let Some(slot) = self.tx.free_slot() else {
            self.counters.tx_full += 1;
            return Err(Error::Full);
        };
        let address = self.tx.buffer_address(slot);
        unsafe {
            write_bytes(address as *mut u8, 0, self.tx.layout.header_bytes);
            copy_nonoverlapping(
                frame.as_ptr(),
                (address + self.tx.layout.header_bytes) as *mut u8,
                frame.len(),
            );
        }
        if self.tx.in_flight == 0 {
            self.tx_deadline = monotonic_ns().saturating_add(TX_TIMEOUT_NS);
        }
        if self.tx.post(slot, frame.len(), false).is_err() {
            self.fail_session("TX publication failed");
            return Err(Error::Completion);
        }
        if !self.ports.notify(TX_QUEUE) {
            self.fail_session("TX notification failed");
            return Err(Error::Completion);
        }
        self.counters.tx_packets += 1;
        self.counters.tx_bytes += frame.len() as u64;
        Ok(())
    }

    fn poll(&mut self) {
        if self.failed {
            return;
        }
        if !self.ports.ack_isr() || !self.device_ready() {
            self.fail_session("transport ownership/config lost");
        } else if self.drain_tx().is_err() || self.drain_rx().is_err() {
            self.fail_session("queue completion failed");
        }
    }

    fn stop(&mut self) -> bool {
        if self.state != DmaState::Active {
            return self.state == DmaState::Retired;
        }
        self.failed = true;
        if self.ports.quiesce() {
            fence(Ordering::SeqCst);
            // Both queue addresses have been reset and PCI can no longer DMA.
            unsafe {
                self.rx.dma.retire_after_reset();
                self.tx.dma.retire_after_reset();
            }
            self.state = DmaState::Retired;
            crate::serial_write(if self.ports.modern() {
                "[NET:virtio] modern reset confirmed, BME off, both queue pointers clear; DMA retired\r\n"
            } else { "[NET:virtio] reset confirmed, BME off, PFNs clear; DMA retired\r\n" });
            true
        } else {
            self.state = DmaState::Quarantined;
            crate::serial_write(if self.ports.modern() {
                "[NET:virtio] modern DMA quarantined after unconfirmed transport retirement\r\n"
            } else { "[NET:virtio] DMA quarantined after unconfirmed reset or PFN clear\r\n" });
            false
        }
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
