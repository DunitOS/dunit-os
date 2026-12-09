//! Polled VirtIO-net using the transitional PCI I/O layout.

use super::dma::DmaRegion;
use super::packet::{Hardware, StartError};
use super::receive::RxQueue;
use super::rings::{Counters, Error};
use crate::clock::monotonic_ns;
use crate::drivers::pci::{self, PciBar, PciDevice};
use crate::hal::{hal_inb, hal_inl, hal_inw, hal_outb, hal_outl, hal_outw};
use core::ptr::{copy_nonoverlapping, read_volatile, write_bytes, write_volatile};
use core::sync::atomic::{fence, Ordering};
use dunit_packet_abi::{MAX_FRAME_LEN, MAX_RECORDS, MIN_FRAME_LEN};

const PCI_IO_ENABLE: u16 = 1;
const PCI_BUS_MASTER: u16 = 1 << 2;
const PCI_INTX_DISABLE: u16 = 1 << 10;
const PORT_BYTES: u32 = 28;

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
const HEADER_BYTES: usize = 10;
const ETHERNET_HEADER_BYTES: usize = 14;
const BUFFER_BYTES: usize = HEADER_BYTES + MAX_FRAME_LEN;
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
        let command = pci::command(device);
        if command == u16::MAX {
            return Err(StartError::Device);
        }
        let restore_command = command & !PCI_BUS_MASTER;
        let mut ports = Self {
            device,
            base: 0,
            restore_command,
        };
        if !ports.bus_master(false) {
            return Err(StartError::Quarantined);
        }
        let bar = pci::read_bar_info(device, 0);
        let PciBar::Io(base) = bar.bar else {
            return Err(StartError::Device);
        };
        if base == 0
            || base > u32::from(u16::MAX) + 1 - PORT_BYTES
            || bar.size < u64::from(PORT_BYTES)
        {
            return Err(StartError::Device);
        }
        ports.base = base as u16;
        let enabled = PCI_IO_ENABLE | PCI_INTX_DISABLE;
        pci::set_command(device, restore_command | enabled);
        let readback = pci::command(device);
        if readback == u16::MAX || readback & (enabled | PCI_BUS_MASTER) != enabled {
            return Err(StartError::Device);
        }
        Ok(ports)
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
        pci::set_command(self.device, (command & !PCI_BUS_MASTER) | master);
        let readback = pci::command(self.device);
        readback != u16::MAX && readback & PCI_BUS_MASTER == master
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

    fn queue_size(&self, index: u16) -> usize {
        self.write16(QUEUE_SELECT, index);
        usize::from(self.read16(QUEUE_SIZE))
    }

    fn install(&self, index: u16, queue: &Queue) -> bool {
        self.write16(QUEUE_SELECT, index);
        if self.read32(QUEUE_PFN) != 0 {
            return false;
        }
        self.write32(QUEUE_PFN, queue.pfn);
        self.read32(QUEUE_PFN) == queue.pfn
    }

    fn notify(&self, index: u16) {
        fence(Ordering::SeqCst);
        self.write16(QUEUE_NOTIFY, index);
    }
}

impl Drop for Ports {
    fn drop(&mut self) {
        pci::set_command(self.device, self.restore_command);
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
    let ports = Ports::open(device).ok()?;
    let features = ports.read32(DEVICE_FEATURES);
    if features == u32::MAX || features & FEATURE_MAC == 0 {
        return None;
    }
    Some((ports.mac()?, ports.link_up(features)))
}

#[repr(C)]
struct Descriptor {
    address: u64,
    length: u32,
    flags: u16,
    next: u16,
}

#[repr(C)]
struct Used {
    id: u32,
    length: u32,
}

struct RingLayout {
    avail: usize,
    used: usize,
    buffers: usize,
    slots: usize,
}

impl RingLayout {
    fn new(size: usize) -> Option<Self> {
        if !(2..=MAX_RING_SIZE).contains(&size) || !size.is_power_of_two() {
            return None;
        }
        let avail = size * size_of::<Descriptor>();
        let used = (avail + 4 + size * 2 + 2).next_multiple_of(PAGE_SIZE);
        let buffers = (used + 4 + size * size_of::<Used>() + 2).next_multiple_of(16);
        let slots = (size / 2).min(MAX_RECORDS);
        Some(Self {
            avail,
            used,
            buffers,
            slots,
        })
    }
}

struct Queue {
    dma: DmaRegion,
    pfn: u32,
    layout: RingLayout,
    size: usize,
    avail_idx: u16,
    used_idx: u16,
    posted: [bool; MAX_RECORDS],
    in_flight: usize,
}

impl Queue {
    fn allocate(size: usize) -> Result<Self, StartError> {
        let layout = RingLayout::new(size).ok_or(StartError::Device)?;
        let bytes = layout.buffers + layout.slots * BUFFER_BYTES;
        let dma = DmaRegion::allocate_below(bytes, 1usize << 32).ok_or(StartError::NoMemory)?;
        let pfn = (dma.physical() / PAGE_SIZE) as u32;
        if pfn == 0 {
            return Err(StartError::NoMemory);
        }
        unsafe {
            write_volatile(
                (dma.virtual_address() + layout.avail) as *mut u16,
                AVAIL_NO_INTERRUPT,
            )
        };
        Ok(Self {
            dma,
            pfn,
            layout,
            size,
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
        self.layout.buffers + slot * BUFFER_BYTES
    }

    fn buffer_address(&self, slot: usize) -> usize {
        self.dma.virtual_address() + self.buffer_offset(slot)
    }

    fn post(&mut self, slot: usize, length: usize, receive: bool) {
        debug_assert!(slot < self.layout.slots && !self.posted[slot] && length <= MAX_FRAME_LEN);
        let head = slot * 2;
        let address = (self.dma.physical() + self.buffer_offset(slot)) as u64;
        let flags = if receive { DESC_WRITE } else { 0 };
        let base = self.dma.virtual_address();
        let desc = base as *mut Descriptor;
        let avail = base + self.layout.avail;
        let ring_slot = usize::from(self.avail_idx) % self.size;
        self.posted[slot] = true;
        self.in_flight += 1;
        unsafe {
            write_volatile(
                desc.add(head),
                Descriptor {
                    address,
                    length: HEADER_BYTES as u32,
                    flags: flags | DESC_NEXT,
                    next: (head + 1) as u16,
                },
            );
            write_volatile(
                desc.add(head + 1),
                Descriptor {
                    address: address + HEADER_BYTES as u64,
                    length: length as u32,
                    flags,
                    next: 0,
                },
            );
            write_volatile((avail + 4 + ring_slot * 2) as *mut u16, head as u16);
            self.avail_idx = self.avail_idx.wrapping_add(1);
            fence(Ordering::Release);
            write_volatile((avail + 2) as *mut u16, self.avail_idx);
        }
    }

    fn complete(&mut self) -> Result<Option<(usize, usize)>, Error> {
        let used = self.dma.virtual_address() + self.layout.used;
        let observed = unsafe { read_volatile((used + 2) as *const u16) };
        let ready = usize::from(observed.wrapping_sub(self.used_idx));
        if ready == 0 {
            return Ok(None);
        }
        if ready > self.in_flight {
            return Err(Error::Completion);
        }
        fence(Ordering::Acquire);
        let entry = usize::from(self.used_idx) % self.size;
        let completion =
            unsafe { read_volatile((used + 4 + entry * size_of::<Used>()) as *const Used) };
        let slot = completion.id as usize / 2;
        if completion.id & 1 != 0 || slot >= self.layout.slots || !self.posted[slot] {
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
    ports: Ports,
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
        let mut ports = Ports::open(device)?;
        if !ports.reset() {
            ports.restore_command |= PCI_INTX_DISABLE;
            return Err(StartError::Quarantined);
        }
        ports.write8(DEVICE_STATUS, ACKNOWLEDGE);
        ports.write8(DEVICE_STATUS, ACKNOWLEDGE | DRIVER);
        let offered = ports.read32(DEVICE_FEATURES);
        if offered == u32::MAX || offered & FEATURE_MAC == 0 {
            return Err(StartError::Device);
        }
        let features = offered & (FEATURE_MAC | FEATURE_STATUS);
        let mac = ports.mac().ok_or(StartError::Device)?;
        ports.write32(GUEST_FEATURES, features);
        let mut rx = Queue::allocate(ports.queue_size(RX_QUEUE))?;
        let mut tx = Queue::allocate(ports.queue_size(TX_QUEUE))?;
        let pending = RxQueue::allocate(MAX_RECORDS).ok_or(StartError::NoMemory)?;
        for slot in 0..rx.layout.slots {
            rx.post(slot, MAX_FRAME_LEN, true);
        }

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
        ctrl.ports
            .write8(DEVICE_STATUS, ACKNOWLEDGE | DRIVER | DRIVER_OK);
        if !ctrl.device_ready() {
            return Err(ctrl.start_error());
        }
        ctrl.ports.notify(RX_QUEUE);
        Ok(ctrl)
    }

    fn device_ready(&self) -> bool {
        let status = self.ports.read8(DEVICE_STATUS);
        status & (ACKNOWLEDGE | DRIVER | DRIVER_OK | NEEDS_RESET | FAILED)
            == ACKNOWLEDGE | DRIVER | DRIVER_OK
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
            let Some((slot, written)) = self.rx.complete()? else {
                break;
            };
            if written > BUFFER_BYTES {
                return Err(Error::Completion);
            }
            let address = self.rx.buffer_address(slot);
            let length = written.saturating_sub(HEADER_BYTES);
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
                        (address + HEADER_BYTES) as *const u8,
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
            self.rx.post(slot, MAX_FRAME_LEN, true);
        }
        if completed_count != 0 {
            self.ports.notify(RX_QUEUE);
        }
        Ok(())
    }

    fn drain_tx(&mut self) -> Result<(), Error> {
        let mut progress = false;
        for _ in 0..self.tx.layout.slots {
            let Some(_) = self.tx.complete()? else { break };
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
        let Some(slot) = self.tx.free_slot() else {
            self.counters.tx_full += 1;
            return Err(Error::Full);
        };
        let address = self.tx.buffer_address(slot);
        unsafe {
            write_bytes(address as *mut u8, 0, HEADER_BYTES);
            copy_nonoverlapping(
                frame.as_ptr(),
                (address + HEADER_BYTES) as *mut u8,
                frame.len(),
            );
        }
        if self.tx.in_flight == 0 {
            self.tx_deadline = monotonic_ns().saturating_add(TX_TIMEOUT_NS);
        }
        self.tx.post(slot, frame.len(), false);
        self.ports.notify(TX_QUEUE);
        self.counters.tx_packets += 1;
        self.counters.tx_bytes += frame.len() as u64;
        Ok(())
    }

    fn poll(&mut self) {
        if self.failed {
            return;
        }
        let _ = self.ports.read8(ISR_STATUS);
        if !self.device_ready() || self.drain_tx().is_err() || self.drain_rx().is_err() {
            self.failed = true;
            self.tx_errors += 1;
            let _ = self.ports.bus_master(false);
        }
    }

    fn stop(&mut self) -> bool {
        if self.state != DmaState::Active {
            return self.state == DmaState::Retired;
        }
        self.failed = true;
        let reset = self.ports.reset();
        let stopped = self.ports.bus_master(false);
        if reset && stopped {
            fence(Ordering::SeqCst);
            // Both queue addresses have been reset and PCI can no longer DMA.
            unsafe {
                self.rx.dma.retire_after_reset();
                self.tx.dma.retire_after_reset();
            }
            self.state = DmaState::Retired;
            true
        } else {
            self.ports.restore_command |= PCI_INTX_DISABLE;
            self.state = DmaState::Quarantined;
            false
        }
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
