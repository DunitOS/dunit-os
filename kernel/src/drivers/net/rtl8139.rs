//! RTL8139 legacy receive ring and four transmit buffers, with polled completions.

use super::{
    dma::DmaRegion,
    packet::{Hardware, StartError},
    receive::RxQueue,
    rings::{self, Counters},
};
use crate::{
    clock::monotonic_ns,
    drivers::pci::{self, PciBar, PciDevice},
    hal::{hal_inb, hal_inl, hal_inw, hal_outb, hal_outl, hal_outw},
};
use core::{
    ptr::{copy_nonoverlapping, read_volatile},
    sync::atomic::{fence, Ordering},
};
use dunit_packet_abi::{MAX_FRAME_LEN, MAX_RECORDS, MIN_FRAME_LEN};

const PCI_IO_ENABLE: u16 = 1;
const PCI_BUS_MASTER: u16 = 1 << 2;
const PCI_INTX_DISABLE: u16 = 1 << 10;
const PORT_BYTES: u32 = 256;

const MAC: u16 = 0x00;
const MULTICAST: u16 = 0x08;
const TX_STATUS: u16 = 0x10;
const TX_ADDRESS: u16 = 0x20;
const RX_ADDRESS: u16 = 0x30;
const COMMAND: u16 = 0x37;
const RX_READ: u16 = 0x38;
const RX_WRITE: u16 = 0x3a;
const INTERRUPT_MASK: u16 = 0x3c;
const INTERRUPT_STATUS: u16 = 0x3e;
const TX_CONFIG: u16 = 0x40;
const RX_CONFIG: u16 = 0x44;
const RX_MISSED: u16 = 0x4c;
const MEDIA_STATUS: u16 = 0x58;
const CPLUS_COMMAND: u16 = 0xe0;

const CHIP_VERSION_MASK: u32 = 0x7cc0_0000;
const RTL8139C: u32 = 0x7400_0000;
const RTL8139C_PLUS: u32 = 0x7480_0000;
const RESET: u8 = 1 << 4;
const ENABLE_RX_TX: u8 = (1 << 3) | (1 << 2);
const RX_EMPTY: u8 = 1;
const LINK_DOWN: u8 = 1 << 2;
const PCI_ERROR: u16 = 1 << 15;
const RX_OVERFLOW: u16 = (1 << 6) | (1 << 4);

const TX_HOST_OWNS: u32 = 1 << 13;
const TX_UNDERRUN: u32 = 1 << 14;
const TX_OK: u32 = 1 << 15;
const TX_OUT_OF_WINDOW: u32 = 1 << 29;
const TX_ABORTED: u32 = 1 << 30;
const TX_FIFO_THRESHOLD_256_BYTES: u32 = 8 << 16;
const TX_SETTINGS: u32 = (3 << 24) | (6 << 8); // 96-bit interframe gap, 1024-byte DMA burst
const RX_SETTINGS: u32 = (7 << 13) | (2 << 11) | (7 << 8) | 0x0e; // 32 KiB, wrap, unicast/multicast/broadcast
const RX_SETTINGS_MASK: u32 = 0x0000_ffbf;
const RX_GOOD: u32 = 1;
const RX_STATUS_MASK: u32 = 0x3f;
const RX_DMA_IN_PROGRESS: usize = 0xfff0;
const RX_HEADER_BYTES: usize = 4;
const FCS_BYTES: usize = 4;
const RX_CURSOR_BIAS: usize = 16;

const RX_BYTES: usize = 32 * 1024;
// Keep a DMA page between the wrapping ring and transmit buffers for RTL8139's
// documented 16-byte receive padding at the end of the ring.
const TX_OFFSET: usize = RX_BYTES + 4096;
const TX_SLOTS: usize = 4;
const TX_BYTES: usize = 2048;
const DMA_BYTES: usize = TX_OFFSET + TX_SLOTS * TX_BYTES;
const RESET_TIMEOUT_NS: u64 = 100_000_000;
const RESET_POLL_LIMIT: usize = 100_000;
const RX_TIMEOUT_NS: u64 = 100_000_000;
const TX_TIMEOUT_NS: u64 = 1_000_000_000;

struct Ports {
    device: PciDevice,
    base: u16,
    restore_command: u16,
    version: u32,
}

impl Ports {
    fn open(device: PciDevice) -> Option<Self> {
        if (
            device.vendor_id,
            device.device_id,
            device.class_code,
            device.subclass,
            device.prog_if,
        ) != (0x10ec, 0x8139, 2, 0, 0)
        {
            return None;
        }
        let original_command = pci::command(device);
        if original_command == u16::MAX {
            return None;
        }
        let restore_command = original_command & !PCI_BUS_MASTER;
        let mut ports = Self {
            device,
            base: 0,
            restore_command,
            version: 0,
        };
        if !ports.bus_master(false) {
            return None;
        }
        let bar = pci::read_bar_info(device, 0);
        let PciBar::Io(base) = bar.bar else {
            return None;
        };
        if base == 0
            || base & (PORT_BYTES - 1) != 0
            || base > u16::MAX as u32 + 1 - PORT_BYTES
            || bar.size < u64::from(PORT_BYTES)
        {
            return None;
        }
        ports.base = base as u16;
        let enabled = PCI_IO_ENABLE | PCI_INTX_DISABLE;
        pci::set_command(device, restore_command | enabled);
        let command = pci::command(device);
        // Older PCI functions can hardwire INTx Disable to zero. Reset
        // verifies the device's own interrupt mask before enabling DMA.
        if command == u16::MAX || command & (PCI_IO_ENABLE | PCI_BUS_MASTER) != PCI_IO_ENABLE {
            return None;
        }
        ports.version = ports.read32(TX_CONFIG) & CHIP_VERSION_MASK;
        matches!(ports.version, RTL8139C | RTL8139C_PLUS).then_some(ports)
    }

    fn read8(&self, register: u16) -> u8 {
        unsafe { hal_inb(self.base + register) }
    }

    fn read16(&self, register: u16) -> u16 {
        unsafe { hal_inw(self.base + register) }
    }

    fn read32(&self, register: u16) -> u32 {
        unsafe { hal_inl(self.base + register) }
    }

    fn write8(&self, register: u16, value: u8) {
        unsafe { hal_outb(self.base + register, value) }
    }

    fn write16(&self, register: u16, value: u16) {
        unsafe { hal_outw(self.base + register, value) }
    }

    fn write32(&self, register: u16, value: u32) {
        unsafe { hal_outl(self.base + register, value) }
    }

    fn mac(&self) -> Option<[u8; 6]> {
        let low = self.read32(MAC).to_le_bytes();
        let high = self.read16(MAC + 4).to_le_bytes();
        let mac = [low[0], low[1], low[2], low[3], high[0], high[1]];
        (mac != [0; 6] && mac[0] & 1 == 0).then_some(mac)
    }

    fn link_up(&self) -> bool {
        self.read8(MEDIA_STATUS) & LINK_DOWN == 0
    }

    fn bus_master(&self, enabled: bool) -> bool {
        let current = pci::command(self.device);
        if current == u16::MAX {
            return false;
        }
        let master = if enabled { PCI_BUS_MASTER } else { 0 };
        pci::set_command(self.device, (current & !PCI_BUS_MASTER) | master);
        let readback = pci::command(self.device);
        readback != u16::MAX && readback & PCI_BUS_MASTER == master
    }

    fn reset(&self) -> bool {
        self.write16(INTERRUPT_MASK, 0);
        self.write8(COMMAND, RESET);
        let deadline = monotonic_ns().saturating_add(RESET_TIMEOUT_NS);
        for _ in 0..RESET_POLL_LIMIT {
            let command = self.read8(COMMAND);
            if command == u8::MAX {
                break;
            }
            if command & (RESET | ENABLE_RX_TX) == 0 {
                self.write16(INTERRUPT_MASK, 0);
                self.write16(INTERRUPT_STATUS, u16::MAX);
                return self.read16(INTERRUPT_MASK) == 0;
            }
            if monotonic_ns() >= deadline {
                break;
            }
            core::hint::spin_loop();
        }
        false
    }
}

impl Drop for Ports {
    fn drop(&mut self) {
        pci::set_command(self.device, self.restore_command);
    }
}

pub(super) fn probe(device: PciDevice) -> Option<([u8; 6], bool)> {
    let ports = Ports::open(device)?;
    Some((ports.mac()?, ports.link_up()))
}

pub(super) struct Controller {
    ports: Ports,
    dma: DmaRegion,
    pending: RxQueue,
    mac: [u8; 6],
    rx_cursor: usize,
    rx_deadline: Option<u64>,
    tx_next: usize,
    tx_deadlines: [Option<u64>; TX_SLOTS],
    counters: Counters,
    tx_errors: u64,
    failed: bool,
    stopped: Option<bool>,
}

impl Controller {
    pub(super) fn start(device: PciDevice) -> Result<Self, StartError> {
        let mut ports = Ports::open(device).ok_or(StartError::Device)?;
        ports.restore_command = (ports.restore_command | PCI_INTX_DISABLE) & !PCI_BUS_MASTER;
        if !ports.reset() {
            return Err(StartError::Quarantined);
        }
        // The C+ variant (including QEMU) resets to the legacy data path.
        if ports.version == RTL8139C_PLUS && ports.read16(CPLUS_COMMAND) & 3 != 0 {
            return Err(StartError::Device);
        }
        let mac = ports.mac().ok_or(StartError::Device)?;
        let dma = DmaRegion::allocate_below(DMA_BYTES, 1usize << 32).ok_or(StartError::NoMemory)?;
        let pending = RxQueue::allocate(MAX_RECORDS).ok_or(StartError::NoMemory)?;
        let mut controller = Self {
            ports,
            dma,
            pending,
            mac,
            rx_cursor: 0,
            rx_deadline: None,
            tx_next: 0,
            tx_deadlines: [None; TX_SLOTS],
            counters: Counters::default(),
            tx_errors: 0,
            failed: false,
            stopped: None,
        };
        if controller.enable() {
            Ok(controller)
        } else if controller.stop() {
            Err(StartError::Device)
        } else {
            Err(StartError::Quarantined)
        }
    }

    fn enable(&mut self) -> bool {
        let ports = &self.ports;
        let base = self.dma.physical() as u32;
        ports.write32(RX_ADDRESS, base);
        for slot in 0..TX_SLOTS {
            ports.write32(
                TX_ADDRESS + slot as u16 * 4,
                base + (TX_OFFSET + slot * TX_BYTES) as u32,
            );
        }
        ports.write32(MULTICAST, u32::MAX);
        ports.write32(MULTICAST + 4, u32::MAX);
        self.dma.publish();
        if !ports.bus_master(true) {
            return false;
        }

        ports.write8(COMMAND, ENABLE_RX_TX);
        ports.write32(TX_CONFIG, TX_SETTINGS);
        ports.write32(RX_CONFIG, RX_SETTINGS);
        ports.write16(RX_READ, 0u16.wrapping_sub(RX_CURSOR_BIAS as u16));
        ports.write32(RX_MISSED, 0);
        let command = ports.read8(COMMAND);
        command != u8::MAX
            && command & (RESET | ENABLE_RX_TX) == ENABLE_RX_TX
            && ports.read32(RX_CONFIG) & RX_SETTINGS_MASK == RX_SETTINGS
    }

    fn fail(&mut self) {
        self.failed = true;
        self.ports.write16(INTERRUPT_MASK, 0);
        self.ports.write8(COMMAND, 0);
        let _ = self.ports.bus_master(false);
        // The normal stop path proves reset completion before reclaiming DMA.
    }

    fn reap_tx(&mut self) {
        for slot in 0..TX_SLOTS {
            let Some(deadline) = self.tx_deadlines[slot] else {
                continue;
            };
            let status = self.ports.read32(TX_STATUS + slot as u16 * 4);
            let complete = TX_HOST_OWNS | TX_OK;
            if status == u32::MAX || status & (TX_ABORTED | TX_OUT_OF_WINDOW) != 0 {
                self.tx_errors += 1;
                self.fail();
                return;
            }
            if status & complete == complete {
                self.tx_deadlines[slot] = None;
                self.counters.tx_completed += 1;
                if status & TX_UNDERRUN != 0 {
                    self.tx_errors += 1;
                }
            } else if monotonic_ns() >= deadline {
                self.tx_errors += 1;
                self.fail();
                return;
            }
        }
    }

    fn drain_rx(&mut self) {
        for _ in 0..MAX_RECORDS {
            let command = self.ports.read8(COMMAND);
            let producer = usize::from(self.ports.read16(RX_WRITE));
            if command == u8::MAX || command & ENABLE_RX_TX != ENABLE_RX_TX || producer >= RX_BYTES
            {
                self.fail();
                return;
            }
            let available = (RX_BYTES + producer - self.rx_cursor) % RX_BYTES;
            if command & RX_EMPTY != 0 {
                self.rx_deadline = None;
                break;
            }
            if available < RX_HEADER_BYTES {
                self.wait_incomplete_rx();
                break;
            }
            // CBR advances past the completed DMA bytes before ownership returns.
            fence(Ordering::Acquire);
            let base = self.dma.virtual_address() as *const u8;
            let header = unsafe { read_volatile(base.add(self.rx_cursor).cast::<u32>()) };
            let header = u32::from_le(header);
            let wire_length = (header >> 16) as usize;
            if wire_length == RX_DMA_IN_PROGRESS {
                self.wait_incomplete_rx();
                break;
            }
            let record_bytes = (RX_HEADER_BYTES + wire_length).next_multiple_of(4);
            if wire_length < FCS_BYTES || record_bytes >= RX_BYTES {
                self.counters.rx_dropped += 1;
                self.fail();
                return;
            }
            if record_bytes > available {
                self.wait_incomplete_rx();
                break;
            }
            self.rx_deadline = None;

            let length = wire_length - FCS_BYTES;
            if header & RX_STATUS_MASK == RX_GOOD
                && (MIN_FRAME_LEN..=MAX_FRAME_LEN).contains(&length)
            {
                if let Some(output) = self.pending.next_buffer() {
                    let start = (self.rx_cursor + RX_HEADER_BYTES) % RX_BYTES;
                    let first = length.min(RX_BYTES - start);
                    // CAPR is advanced only after both portions have been copied.
                    unsafe {
                        copy_nonoverlapping(base.add(start), output.as_mut_ptr(), first);
                        if first < length {
                            copy_nonoverlapping(
                                base,
                                output.as_mut_ptr().add(first),
                                length - first,
                            );
                        }
                    }
                    self.pending.commit(length);
                    self.counters.rx_packets += 1;
                    self.counters.rx_bytes += length as u64;
                } else {
                    self.counters.rx_dropped += 1;
                }
            } else {
                self.counters.rx_dropped += 1;
            }
            self.rx_cursor = (self.rx_cursor + record_bytes) % RX_BYTES;
            fence(Ordering::SeqCst);
            self.ports.write16(
                RX_READ,
                (self.rx_cursor as u16).wrapping_sub(RX_CURSOR_BIAS as u16),
            );
        }
    }

    fn wait_incomplete_rx(&mut self) {
        let now = monotonic_ns();
        let deadline = *self
            .rx_deadline
            .get_or_insert(now.saturating_add(RX_TIMEOUT_NS));
        if now >= deadline {
            self.counters.rx_dropped += 1;
            self.fail();
        }
    }
}

impl Hardware for Controller {
    fn mac(&self) -> [u8; 6] {
        self.mac
    }

    fn link_up(&mut self) -> bool {
        !self.failed && self.ports.link_up()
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
        !self.failed && self.tx_deadlines[self.tx_next].is_none()
    }

    fn rx_frame(&self, index: usize) -> Option<&[u8]> {
        self.pending.get(index)
    }

    fn consume_rx(&mut self, count: usize) {
        self.pending.consume(count);
    }

    fn submit_packet(&mut self, frame: &[u8]) -> Result<(), rings::Error> {
        if !(MIN_FRAME_LEN..=MAX_FRAME_LEN).contains(&frame.len()) {
            return Err(rings::Error::InvalidLength);
        }
        if self.tx_deadlines[self.tx_next].is_some() {
            self.reap_tx();
        }
        if self.failed {
            return Err(rings::Error::Completion);
        }
        if !self.tx_ready() {
            self.counters.tx_full += 1;
            return Err(rings::Error::Full);
        }
        let slot = self.tx_next;
        let register = TX_STATUS + slot as u16 * 4;
        let status = self.ports.read32(register);
        if status == u32::MAX || status & TX_HOST_OWNS == 0 {
            self.fail();
            return Err(rings::Error::Completion);
        }
        let buffer = self.dma.virtual_address() + TX_OFFSET + slot * TX_BYTES;
        unsafe { copy_nonoverlapping(frame.as_ptr(), buffer as *mut u8, frame.len()) };
        fence(Ordering::SeqCst);
        self.tx_deadlines[slot] = Some(monotonic_ns().saturating_add(TX_TIMEOUT_NS));
        self.ports
            .write32(register, TX_FIFO_THRESHOLD_256_BYTES | frame.len() as u32);
        self.tx_next = (slot + 1) % TX_SLOTS;
        self.counters.tx_packets += 1;
        self.counters.tx_bytes += frame.len() as u64;
        Ok(())
    }

    fn poll(&mut self) {
        if self.failed {
            return;
        }
        let status = self.ports.read16(INTERRUPT_STATUS);
        if status & PCI_ERROR != 0 {
            self.fail();
            return;
        }
        self.reap_tx();
        if self.failed {
            return;
        }
        self.drain_rx();
        if self.failed {
            return;
        }
        let missed = self.ports.read32(RX_MISSED);
        if missed == u32::MAX {
            self.fail();
            return;
        }
        let missed = missed & 0x00ff_ffff;
        if missed != 0 {
            self.counters.rx_dropped += u64::from(missed);
            self.ports.write32(RX_MISSED, 0);
        } else if status & RX_OVERFLOW != 0 {
            self.counters.rx_dropped += 1;
        }
        if status != 0 {
            self.ports.write16(INTERRUPT_STATUS, status);
        }
    }

    fn stop(&mut self) -> bool {
        if let Some(stopped) = self.stopped {
            return stopped;
        }
        self.failed = true;
        let reset = self.ports.reset();
        let master_disabled = self.ports.bus_master(false);
        let stopped =
            reset && master_disabled && self.ports.read8(COMMAND) & (RESET | ENABLE_RX_TX) == 0;
        if stopped {
            unsafe { self.dma.retire_after_reset() };
        }
        self.stopped = Some(stopped);
        stopped
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
