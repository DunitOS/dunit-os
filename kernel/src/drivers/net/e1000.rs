//! E1000 legacy descriptor mode on PCI and PCIe controllers.
use super::receive::RxQueue;
use super::rings::{Error as RingError, Rings, COUNT};
#[cfg(any(feature = "boot-smoke-tests", test))]
use super::rings::BUFFER;
use dunit_packet_abi::{MIN_FRAME_LEN, MAX_FRAME_LEN};

const CTRL: usize = 0x0000;
const STATUS: usize = 0x0008;
const EECD: usize = 0x0010;
const CTRL_EXT: usize = 0x0018;
const MDIC: usize = 0x0020;
pub(super) const ICR: usize = 0x00c0;
pub(super) const IMC: usize = 0x00d8;
const IMS: usize = 0x00d0;
const ICS: usize = 0x00c8;
const INTERRUPTS: u32 = 1 | (1 << 2) | (1 << 4) | (1 << 6) | (1 << 7); // TXDW, LSC, RXDMT0, RXO, RXT0
#[cfg(any(feature = "boot-smoke-tests", test))]
pub(super) const FRAME_SIZE: usize = 128;
#[cfg(any(feature = "boot-smoke-tests", test))]
pub(super) const HOST_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x00, 0x00, 0x01];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Chip {
    I82540Em,
    I82544Gc,
    I82545Em,
    I82574L,
}

impl Chip {
    pub(super) fn from_pci(vendor: u16, device: u16) -> Option<Self> {
        match (vendor, device) {
            (0x8086, 0x100e) => Some(Self::I82540Em),
            (0x8086, 0x100c) => Some(Self::I82544Gc),
            (0x8086, 0x100f) => Some(Self::I82545Em),
            (0x8086, 0x10d3) => Some(Self::I82574L),
            _ => None,
        }
    }

    pub(super) fn supports_pci_mode(self, status: u32) -> bool {
        // The 82544 PCI-X alignment erratum requires a second TX descriptor
        // for some frames. This ring uses one descriptor per frame.
        self != Self::I82544Gc || status & STATUS_PCIX_MODE == 0
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Packet,
    #[cfg(any(feature = "boot-smoke-tests", test))]
    ExternalDiagnostic,
    #[cfg(any(feature = "boot-smoke-tests", test))]
    Loopback,
}

impl Mode {
    fn uses_irq(self) -> bool {
        #[cfg(any(feature = "boot-smoke-tests", test))]
        if self == Self::Loopback {
            return false;
        }
        true
    }
}
const RCTL: usize = 0x0100;
const TCTL: usize = 0x0400;
const TIPG: usize = 0x0410;
const EXTCNF_CTRL: usize = 0x0f00;
const PBA: usize = 0x1000;
const RDBAL: usize = 0x2800;
const RDBAH: usize = 0x2804;
const RDLEN: usize = 0x2808;
const RDH: usize = 0x2810;
const RDT: usize = 0x2818;
const TDBAL: usize = 0x3800;
const TDBAH: usize = 0x3804;
const TDLEN: usize = 0x3808;
const TDH: usize = 0x3810;
const TDT: usize = 0x3818;
const TXDCTL: usize = 0x3828;
const RXCSUM: usize = 0x5000;
const RFCTL: usize = 0x5008;
const RAL: usize = 0x5400;
const RAH: usize = 0x5404;
const GCR2: usize = 0x5b64;
const RESET: u32 = 1 << 26;
const CTRL_MASTER_DISABLE: u32 = 1 << 2;
const STATUS_MASTER_ENABLED: u32 = 1 << 19;
const STATUS_PCIX_MODE: u32 = 1 << 13;
const CTRL_EXT_EEPROM_RESET: u32 = 1 << 13;
const EECD_AUTO_READ_DONE: u32 = 1 << 9;
const EECD_FLASH_TYPE: u32 = 3 << 15;
const MDIO_SW_OWNERSHIP: u32 = 1 << 5;
const RFCTL_EXTENDED_DESCRIPTORS: u32 = 1 << 15;
const TXDCTL_WB_THRESHOLD: u32 = 0x3f << 16;
const TXDCTL_DESCRIPTOR_GRANULARITY: u32 = (1 << 24) | (1 << 22) | (1 << 16);
const PHY_LOOPBACK: u16 = 1 << 14;
// QEMU's 82540EM receive-control handler suppresses receive for 1000 ms
// after every RCTL write. This private reference-device diagnostic settles
// before sending its first frame; per-frame deadlines stay at 100 ms.
#[cfg(any(feature = "boot-smoke-tests", test))]
const RX_STARTUP_NS: u64 = 1_010_000_000;
const BUDGET_NS: u64 = 100_000_000;
// A routed edge is an optimization, not a requirement for forward progress.
// This timer fallback is far slower than the normal INTx path and bounded to
// one ring drain per interval. A stalled TX must not leave the owner waiting
// indefinitely or allow its backing to be freed without a proven reset.
const IRQ_WATCHDOG_NS: u64 = 50_000_000;
const TX_STALL_NS: u64 = 2_000_000_000;
const POLL_LIMIT: usize = 1_000_000;
#[cfg(any(feature = "boot-smoke-tests", test))]
pub(super) const TEST_PACKETS: usize = COUNT * 3 + 7;

pub(super) trait Registers {
    fn read(&mut self, offset: usize) -> u32;
    fn write(&mut self, offset: usize, value: u32);
    /// PCI 8254x reset uses indexed I/O on hardware. The mapped backend
    /// handles the different reset transport of the QEMU PCI models.
    fn reset_legacy(&mut self, value: u32) -> bool;
    fn bus_master(&mut self, enabled: bool) -> bool;
    /// Driver reset and BME-off must precede destructive PCI resource sizing.
    fn validate_resources(&mut self) -> bool;
    /// Permanently disable untrusted device decodes/mastering on this owner.
    fn quarantine(&mut self);
    fn now_ns(&self) -> u64;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Error {
    Reset,
    NoMemory,
    Registers,
    BusMaster,
    #[cfg(any(feature = "boot-smoke-tests", test))]
    Transmit,
    #[cfg(any(feature = "boot-smoke-tests", test))]
    Receive,
    Timeout,
    #[cfg(any(feature = "boot-smoke-tests", test))]
    Payload,
    Stop,
}
fn wait_register(io: &mut impl Registers, offset: usize, mask: u32, expected: u32) -> bool {
    let deadline = io.now_ns().saturating_add(BUDGET_NS);
    for _ in 0..POLL_LIMIT {
        let value = io.read(offset);
        if value == u32::MAX {
            break;
        }
        if value & mask == expected {
            return true;
        }
        if io.now_ns() >= deadline {
            break;
        }
        core::hint::spin_loop();
    }
    false
}

fn settle(io: &impl Registers, ns: u64) -> bool {
    let deadline = io.now_ns().saturating_add(ns);
    for _ in 0..10 * POLL_LIMIT {
        if io.now_ns() >= deadline {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn reset_82574(io: &mut impl Registers, control: u32) -> bool {
    let eecd = io.read(EECD);
    let extcnf = io.read(EXTCNF_CTRL);
    if eecd == u32::MAX || extcnf == u32::MAX {
        return false;
    }
    // Firmware owns MDIO after reset. Hardware grants SW_OWNERSHIP by
    // allowing the request bit to stick on readback.
    io.write(EXTCNF_CTRL, extcnf | MDIO_SW_OWNERSHIP);
    if !wait_register(io, EXTCNF_CTRL, MDIO_SW_OWNERSHIP, MDIO_SW_OWNERSHIP) {
        return false;
    }

    io.write(CTRL, control | RESET);
    let reset_done = wait_register(io, CTRL, RESET, 0);
    let extcnf = io.read(EXTCNF_CTRL);
    if extcnf == u32::MAX {
        return false;
    }
    io.write(EXTCNF_CTRL, extcnf & !MDIO_SW_OWNERSHIP);
    if !reset_done {
        return false;
    }
    if eecd & EECD_FLASH_TYPE == EECD_FLASH_TYPE && !reload_eeprom(io) {
        return false;
    }
    // PHY configuration begins when NVM autoload finishes. Allow at least
    // 25 ms even when the fallback monotonic clock ticks every 10 ms.
    wait_register(io, EECD, EECD_AUTO_READ_DONE, EECD_AUTO_READ_DONE)
        && settle(io, 35_000_000)
}

fn reload_eeprom(io: &mut impl Registers) -> bool {
    let control = io.read(CTRL_EXT);
    if control == u32::MAX {
        return false;
    }
    io.write(CTRL_EXT, control | CTRL_EXT_EEPROM_RESET);
    io.read(STATUS) != u32::MAX
}

fn reset(io: &mut impl Registers, chip: Chip) -> bool {
    let control = io.read(CTRL);
    if control == u32::MAX {
        return false;
    }
    if chip == Chip::I82574L {
        io.write(CTRL, control | CTRL_MASTER_DISABLE);
        if !wait_register(io, STATUS, STATUS_MASTER_ENABLED, 0) {
            return false;
        }
    }
    io.write(IMC, u32::MAX);
    io.write(RCTL, 0);
    io.write(TCTL, 1 << 3); // PSP with TX disabled
    // Drain PCI transactions before reset. Add a tick for the PIT fallback.
    if io.read(STATUS) == u32::MAX || !settle(io, 20_000_000) {
        return false;
    }
    let control = io.read(CTRL);
    if control == u32::MAX {
        return false;
    }
    // Latch the receive FIFO allocation at reset. Leave at least 8 KiB for TX.
    io.write(PBA, if chip == Chip::I82574L { 32 } else { 48 });
    let done = if chip == Chip::I82574L {
        reset_82574(io, control)
    } else {
        io.reset_legacy(control | RESET)
            && wait_register(io, CTRL, RESET, 0)
            && (chip != Chip::I82544Gc || reload_eeprom(io))
            && settle(io, 15_000_000)
    };
    if !done {
        return false;
    }
    io.write(IMC, u32::MAX);
    let _ = io.read(ICR);
    io.read(STATUS) != u32::MAX
}

const RING_REGISTERS: [usize; 10] = [RDBAL, RDBAH, RDLEN, RDH, RDT, TDBAL, TDBAH, TDLEN, TDH, TDT];

fn engines_stopped(io: &mut impl Registers) -> bool {
    io.read(RCTL) & 2 == 0 && io.read(TCTL) & 2 == 0
}

/// The reset and PCI master-off proof must precede clearing old ring pointers.
/// Posted MMIO writes are observed before any backing can be released or a
/// fresh owner can publish addresses. A readback of all ones never qualifies.
fn clear_ring_registers(io: &mut impl Registers) -> bool {
    if !engines_stopped(io) { return false; }
    for offset in RING_REGISTERS { io.write(offset, 0); }
    io.read(STATUS) != u32::MAX && engines_stopped(io)
        && RING_REGISTERS.iter().all(|&offset| io.read(offset) == 0)
}

fn publish_ring_registers(io: &mut impl Registers, rx: u64, tx: u64) -> bool {
    if !engines_stopped(io) { return false; }
    let values = [rx as u32, (rx >> 32) as u32, (COUNT * 16) as u32, 0, (COUNT - 1) as u32,
        tx as u32, (tx >> 32) as u32, (COUNT * 16) as u32, 0, 0];
    for (&offset, &value) in RING_REGISTERS.iter().zip(values.iter()) { io.write(offset, value); }
    io.read(STATUS) != u32::MAX && engines_stopped(io)
        && RING_REGISTERS.iter().zip(values).all(|(&offset, value)| io.read(offset) == value)
}

fn configure_82574(io: &mut impl Registers) -> Result<(), Error> {
    let filter = io.read(RFCTL);
    let tx = io.read(TXDCTL);
    let pcie = io.read(GCR2);
    if [filter, tx, pcie].contains(&u32::MAX) {
        return Err(Error::Registers);
    }
    // Keep queue zero in legacy descriptor mode with one descriptor per
    // Ethernet frame. Let netd validate checksums in the copied frames.
    io.write(PBA, 32);
    io.write(RFCTL, filter & !RFCTL_EXTENDED_DESCRIPTORS);
    io.write(RXCSUM, 0);
    io.write(TXDCTL, (tx & !TXDCTL_WB_THRESHOLD) | TXDCTL_DESCRIPTOR_GRANULARITY);
    // Intel's 82574 PCIe completion erratum requires GCR2 bit zero.
    io.write(GCR2, pcie | 1);
    Ok(())
}
fn mdio(io: &mut impl Registers, command: u32) -> Result<u16, Error> {
    io.write(MDIC, command | (1 << 21)); // reference PHY address 1
    let deadline = io.now_ns().saturating_add(BUDGET_NS);
    for _ in 0..POLL_LIMIT {
        let result = io.read(MDIC);
        if result & (1 << 28) != 0 {
            if result & (1 << 30) != 0 {
                return Err(Error::Registers);
            }
            return Ok(result as u16);
        }
        if io.now_ns() >= deadline {
            break;
        }
        core::hint::spin_loop();
    }
    Err(Error::Timeout)
}
fn read_phy(io: &mut impl Registers) -> Result<u16, Error> {
    mdio(io, 1 << 27) // BMCR register 0, MDIC read
}
fn write_phy(io: &mut impl Registers, value: u16) -> Result<(), Error> {
    mdio(io, (1 << 26) | value as u32)?;
    if read_phy(io)? != value {
        return Err(Error::Registers);
    }
    Ok(())
}
#[cfg(any(feature = "boot-smoke-tests", test))]
pub(super) struct Snapshot {
    pub registers: [(usize, u32); 13],
    pub sequence: usize,
    pub tx_completed: u64,
    pub rx_packets: u64,
    pub rx_dropped: u64,
}
pub(super) struct Controller<R: Registers> {
    io: R,
    chip: Chip,
    rings: Rings,
    armed: bool,
    quarantined: bool,
    failed: bool,
    mac: [u8; 6],
    restore_phy: Option<u16>,
    #[cfg(any(feature = "boot-smoke-tests", test))]
    sequence: usize,
    mode: Mode,
    #[cfg(any(feature = "boot-smoke-tests", test))]
    ready_at: u64,
    pending: Option<RxQueue>,
    #[cfg(any(feature = "boot-smoke-tests", test))]
    irq_count: u64,
    rx_overruns: u64,
    tx_errors: u64,
    tx_deadline_ns: Option<u64>,
    next_watchdog_ns: u64,
    watchdog_reported: bool,
}
impl<R: Registers> Controller<R> {
    #[cfg(any(feature = "boot-smoke-tests", test))]
    pub fn start(io: R) -> Result<Self, Error> {
        Self::start_mode(io, Chip::I82540Em, Mode::Loopback)
    }

    #[cfg(any(feature = "boot-smoke-tests", test))]
    pub fn start_external(io: R) -> Result<Self, Error> {
        Self::start_mode(io, Chip::I82540Em, Mode::ExternalDiagnostic)
    }

    pub fn start_packet(io: R, chip: Chip) -> Result<Self, Error> {
        Self::start_mode(io, chip, Mode::Packet)
    }

    fn start_mode(mut io: R, chip: Chip, mode: Mode) -> Result<Self, Error> {
        let status = io.read(STATUS);
        if status == u32::MAX || !chip.supports_pci_mode(status) {
            return Err(Error::Registers);
        }
        if !reset(&mut io, chip) {
            let _ = io.bus_master(false);
            io.quarantine();
            return Err(Error::Reset);
        }
        if !io.bus_master(false) || !io.validate_resources() || !clear_ring_registers(&mut io) {
            io.quarantine();
            return Err(Error::Stop);
        }
        if chip == Chip::I82574L {
            configure_82574(&mut io)?;
        }
        let low = io.read(RAL);
        let high = io.read(RAH);
        let mac = [
            low as u8,
            (low >> 8) as u8,
            (low >> 16) as u8,
            (low >> 24) as u8,
            high as u8,
            (high >> 8) as u8,
        ];
        if high & (1 << 31) == 0 || mac == [0; 6] || mac[0] & 1 != 0 {
            return Err(Error::Registers);
        }
        let original_phy = if chip == Chip::I82574L {
            // The NVM autoload initializes the PHY. Keep its applied link
            // policy and avoid changing PHY pages owned by manageability.
            None
        } else {
            Some(read_phy(&mut io)?)
        };
        let pending = if mode.uses_irq() {
            let capacity = if mode == Mode::Packet { COUNT } else { 8 };
            Some(RxQueue::allocate(capacity).ok_or(Error::NoMemory)?)
        } else {
            None
        };
        let rings = Rings::allocate().ok_or(Error::NoMemory)?;
        let mut device = Self {
            io,
            chip,
            rings,
            armed: false,
            quarantined: false,
            failed: false,
            mac,
            restore_phy: None,
            #[cfg(any(feature = "boot-smoke-tests", test))]
            sequence: 0,
            mode,
            #[cfg(any(feature = "boot-smoke-tests", test))]
            ready_at: 0,
            pending,
            #[cfg(any(feature = "boot-smoke-tests", test))]
            irq_count: 0,
            rx_overruns: 0,
            tx_errors: 0,
            tx_deadline_ns: None,
            next_watchdog_ns: 0,
            watchdog_reported: false,
        };
        let rx = device.rings.rx_physical();
        let tx = device.rings.tx_physical();
        // Once a pointer may be visible to hardware, ordinary Drop must never
        // reclaim its backing, even if a subsequent register write fails.
        device.rings.publish();
        device.armed = true;
        if !publish_ring_registers(&mut device.io, rx, tx) {
            device.stop()?;
            return Err(Error::Registers);
        }
        if !device.io.bus_master(true) {
            device.stop()?;
            return Err(Error::BusMaster);
        }
        // The reference QEMU device implements PHY BMCR loopback, not RCTL's
        // MAC loopback selector. Disable autonegotiation during the local test.
        if let Some(original_phy) = original_phy {
            device.restore_phy = Some(original_phy);
            let phy = if mode.uses_irq() {
                original_phy & !PHY_LOOPBACK
            } else {
                (original_phy & !(1 << 12)) | PHY_LOOPBACK
            };
            if let Err(error) = write_phy(&mut device.io, phy) {
                device.stop()?;
                return Err(error);
            }
        }
        // PHY-local loopback never emits diagnostic frames onto the wire.
        // Legacy 2 KiB RX buffers, accept multicast (for IPv6 NDP) and broadcast, strip FCS; no jumbo frames.
        let control = device.io.read(CTRL);
        if control == u32::MAX {
            device.stop()?;
            return Err(Error::Registers);
        }
        let mut control = control | (1 << 6); // SLU
        if chip == Chip::I82574L {
            control &= !CTRL_MASTER_DISABLE;
        }
        device.io.write(CTRL, control);
        device.io.write(TIPG, 8 | (8 << 10) | (6 << 20));
        device
            .io
            .write(TCTL, 2 | (1 << 3) | (15 << 4) | (63 << 12) | (1 << 24));
        device.io.write(RCTL, 2 | (1 << 4) | (1 << 15) | (1 << 26));
        if device.io.read(STATUS) == u32::MAX {
            device.stop()?;
            return Err(Error::Registers);
        } // flush posted setup writes
        #[cfg(any(feature = "boot-smoke-tests", test))]
        {
            device.ready_at = device.io.now_ns().saturating_add(RX_STARTUP_NS);
            if !mode.uses_irq() {
                for _ in 0..100_000_000usize {
                    if device.io.now_ns() >= device.ready_at {
                        return Ok(device);
                    }
                    core::hint::spin_loop();
                }
                return Err(Error::Timeout);
            }
        }
        Ok(device)
    }

    #[cfg(any(feature = "boot-smoke-tests", test))]
    pub fn ready_at(&self) -> u64 {
        self.ready_at
    }

    pub fn enable_irq(&mut self) {
        let _ = self.io.read(ICR);
        self.next_watchdog_ns = self.io.now_ns().saturating_add(IRQ_WATCHDOG_NS);
        self.resume_irq();
    }

    pub fn mask_irq(&mut self) {
        self.io.write(IMC, u32::MAX);
        let _ = self.io.read(STATUS);
    }

    pub(super) fn resume_irq(&mut self) {
        if self.failed || !self.armed { return; }
        self.io.write(IMS, INTERRUPTS);
        // Descriptor completion can arrive while causes are masked. Keep the
        // drain bounded without requiring a new wire edge for pending data.
        let pending = (if self.rings.rx_ready() { 1 << 7 } else { 0 })
            | (if self.rings.tx_completion_ready() { 1 } else { 0 });
        if pending != 0 {
            self.io.write(ICS, pending);
        }
        let _ = self.io.read(STATUS);
    }

    pub(super) fn registers(&self) -> &R {
        &self.io
    }

    /// The external diagnostic services its dedicated IRQ directly.
    #[cfg(any(feature = "boot-smoke-tests", test))]
    pub fn handle_irq(&mut self) -> bool {
        if !self.armed || self.failed || self.pending.is_none() {
            return false;
        }
        let cause = self.io.read(ICR);
        if cause == 0 {
            return false;
        }
        if cause != u32::MAX {
            self.mask_irq();
        }
        self.service_irq(cause);
        if !self.failed {
            self.resume_irq();
        }
        cause != u32::MAX
    }

    /// Drain at most one ring after the source has latched the cause and
    /// masked interrupts on the controller.
    pub(super) fn service_irq(&mut self, cause: u32) {
        #[cfg(any(feature = "boot-smoke-tests", test))]
        if self.pending.is_some() && cause != u32::MAX {
            self.irq_count += 1;
        }
        self.service_rings(cause);
    }

    /// Only the packet owner may use the timer fallback. The dedicated native
    /// external INTx diagnostic remains strictly interrupt-driven.
    pub(super) fn watchdog_due(&mut self) -> bool {
        if self.mode != Mode::Packet || !self.armed || self.failed { return false; }
        let now = self.io.now_ns();
        if now < self.next_watchdog_ns { return false; }
        self.next_watchdog_ns = now.saturating_add(IRQ_WATCHDOG_NS);
        true
    }

    /// Call while holding the IRQ-source leaf lock, with no pending latched
    /// cause. Mask/flush before reading ICR, just as the hard IRQ does.
    pub(super) fn latch_watchdog(&mut self) -> u32 {
        self.mask_irq();
        self.io.read(ICR)
    }

    /// Call outside the IRQ-source lock; RX copies and TX reclamation retain
    /// the session owner lock. Only the normal retirement path may free DMA.
    pub(super) fn service_watchdog(&mut self, cause: u32) {
        let before = (self.rings.counters.rx_packets, self.rings.counters.tx_completed);
        self.service_rings(cause);
        let after = (self.rings.counters.rx_packets, self.rings.counters.tx_completed);
        if !self.failed && !self.watchdog_reported && after != before {
            self.watchdog_reported = true;
            crate::serial_write("[NET:e1000] deferred INTx watchdog recovered descriptor progress\r\n");
        }
    }

    /// Drain one ring when there is no working legacy interrupt route.
    /// IMS stays masked and descriptors can complete even with no ICR cause.
    pub(super) fn poll_packet(&mut self) {
        let cause = self.io.read(ICR);
        self.service_rings(cause);
    }

    fn fail(&mut self) {
        self.failed = true;
        self.mask_irq();
        // Best effort now, and require reset + PCI readback on stop. DMA
        // stays published until that owner confirms all pointer retirement.
        let _ = self.io.bus_master(false);
    }

    fn service_rings(&mut self, cause: u32) {
        if !self.armed || self.failed || self.pending.is_none() { return; }
        if cause == u32::MAX {
            self.fail();
            return;
        }
        if cause & (1 << 6) != 0 {
            self.rx_overruns += 1;
            if self.mode != Mode::Packet {
                self.fail();
                return;
            }
        }
        let completed_before = self.rings.counters.tx_completed;
        let idle = match self.rings.complete() {
            Ok(idle) => idle,
            Err(_) => {
                self.tx_errors += 1;
                self.fail();
                return; // never recycle an RX descriptor on a failed session
            }
        };
        if idle {
            self.tx_deadline_ns = None;
        } else if let Some(deadline) = self.tx_deadline_ns {
            let now = self.io.now_ns();
            if self.rings.counters.tx_completed != completed_before {
                self.tx_deadline_ns = Some(now.saturating_add(TX_STALL_NS));
            } else if now >= deadline {
                self.tx_errors += 1;
                self.fail();
                crate::serial_write("[NET:e1000] TX completion stalled; session failed, DMA retained\r\n");
                return;
            }
        }
        let (minimum, maximum) = if self.mode == Mode::Packet {
            (MIN_FRAME_LEN, MAX_FRAME_LEN)
        } else {
            (0, 128)
        };
        for _ in 0..COUNT {
            let pending = self.pending.as_mut().unwrap();
            let tail = match pending.next_buffer() {
                Some(buffer) => self.rings.receive(&mut buffer[..maximum]),
                None => self.rings.receive(&mut []),
            };
            let Some((tail, result)) = tail else { break; };
            match result {
                Ok(length) if length >= minimum => pending.commit(length),
                Ok(_) => {
                    self.rings.counters.rx_dropped += 1;
                    if self.mode != Mode::Packet { self.fail(); return; }
                }
                Err(_) if self.mode != Mode::Packet => { self.fail(); return; }
                Err(_) => (), // production packet drops remain recoverable
            }
            self.io.write(RDT, tail);
        }
    }

    pub fn mac(&self) -> [u8; 6] {
        self.mac
    }

    pub fn link_up(&mut self) -> bool {
        if self.failed || !self.armed { return false; }
        let status = self.io.read(STATUS);
        status != u32::MAX && status & (1 << 1) != 0
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn counters(&self) -> &super::rings::Counters {
        &self.rings.counters
    }

    pub fn rx_drops(&self) -> u64 {
        self.rings.counters.rx_dropped + self.rx_overruns
    }

    pub fn tx_errors(&self) -> u64 {
        self.tx_errors + self.rings.counters.tx_full
    }

    pub fn tx_ready(&self) -> bool {
        self.armed && !self.failed && self.rings.tx_ready()
    }

    pub fn rx_frame(&self, index: usize) -> Option<&[u8]> {
        self.pending.as_ref()?.get(index)
    }

    pub fn consume_rx(&mut self, count: usize) {
        if let Some(pending) = self.pending.as_mut() {
            pending.consume(count);
        }
    }

    pub fn submit_packet(&mut self, frame: &[u8]) -> Result<(), RingError> {
        if !self.armed || self.failed { return Err(RingError::Completion); }
        let tail = self.rings.submit(frame)?;
        if self.tx_deadline_ns.is_none() {
            self.tx_deadline_ns = Some(self.io.now_ns().saturating_add(TX_STALL_NS));
        }
        self.io.write(TDT, tail);
        Ok(())
    }

    #[cfg(any(feature = "boot-smoke-tests", test))]
    pub fn submit_external(&mut self, sequence: usize) -> Result<(), Error> {
        if self.mode != Mode::ExternalDiagnostic || !self.armed || self.failed { return Err(Error::Stop); }
        let mut packet = [0; FRAME_SIZE];
        packet[..6].copy_from_slice(&HOST_MAC);
        packet[6..12].copy_from_slice(&self.mac);
        packet[12..14].copy_from_slice(&[0x88, 0xb5]);
        for (index, byte) in packet[14..].iter_mut().enumerate() {
            *byte = (sequence as u8).wrapping_mul(37).wrapping_add(index as u8);
        }
        self.sequence = sequence;
        let tail = self.rings.submit(&packet).map_err(|_| Error::Transmit)?;
        self.io.write(TDT, tail);
        Ok(())
    }
    /// Reads CPU-owned queue/counters only. A descriptor can advance this probe
    /// exclusively through handle_irq, so polling cannot conceal missing IRQs.
    #[cfg(any(feature = "boot-smoke-tests", test))]
    pub fn external_progress(&mut self, sequence: usize) -> Result<bool, Error> {
        if self.failed || !self.armed { return Err(Error::Receive); }
        let Some(frame) = self.rx_frame(0) else { return Ok(false); };
        if frame.len() != FRAME_SIZE || frame[..6] != self.mac
            || frame[6..12] != HOST_MAC || frame[12..14] != [0x88, 0xb5]
        { self.fail(); return Err(Error::Payload); }
        for (index, byte) in frame[14..].iter().enumerate() {
            let sent = (sequence as u8).wrapping_mul(37).wrapping_add(index as u8);
            if *byte != (sent ^ 0xa5) { self.fail(); return Err(Error::Payload); }
        }
        self.consume_rx(1);
        Ok(true)
    }
    #[cfg(any(feature = "boot-smoke-tests", test))]
    pub fn external_complete(&self) -> Result<bool, Error> {
        if self.failed || !self.armed { return Err(Error::Receive); }
        let c = &self.rings.counters;
        Ok(self.irq_count > 0 && self.rx_frame(0).is_none()
            && c.tx_packets == TEST_PACKETS as u64 && c.tx_completed == TEST_PACKETS as u64
            && c.rx_packets == TEST_PACKETS as u64 && c.rx_dropped == 0
            && c.tx_bytes == (TEST_PACKETS * FRAME_SIZE) as u64
            && c.rx_bytes == (TEST_PACKETS * FRAME_SIZE) as u64)
    }
    #[cfg(any(feature = "boot-smoke-tests", test))]
    pub fn irq_count(&self) -> u64 { self.irq_count }
    #[cfg(any(feature = "boot-smoke-tests", test))]
    pub fn diagnostic(&mut self) -> Result<(), Error> {
        if self.failed || !self.armed {
            return Err(Error::Stop);
        }
        let result = self.run_packets();
        if result.is_err() { self.fail(); }
        result
    }
    #[cfg(any(feature = "boot-smoke-tests", test))]
    fn run_packets(&mut self) -> Result<(), Error> {
        let mut packet = [0u8; 128];
        let mut received = [0u8; BUFFER];
        packet[..6].copy_from_slice(&self.mac);
        packet[6..12].copy_from_slice(&self.mac);
        packet[12..14].copy_from_slice(&[0x88, 0xb5]); // local experimental EtherType
        for sequence in 0..TEST_PACKETS {
            self.sequence = sequence;
            for (index, byte) in packet[14..].iter_mut().enumerate() {
                *byte = (sequence as u8).wrapping_mul(37).wrapping_add(index as u8);
            }
            let tail = self.rings.transmit(&packet).map_err(|_| Error::Transmit)?;
            self.io.write(TDT, tail);
            let deadline = self.io.now_ns().saturating_add(BUDGET_NS);
            let mut matched = false;
            for _ in 0..POLL_LIMIT {
                if let Some((tail, result)) = self.rings.receive(&mut received) {
                    self.io.write(RDT, tail);
                    let length = result.map_err(|_| Error::Receive)?;
                    if length != packet.len() || received[..length] != packet {
                        return Err(Error::Payload);
                    }
                    matched = true;
                    break;
                }
                if self.io.now_ns() >= deadline {
                    break;
                }
                core::hint::spin_loop();
            }
            if !matched {
                return Err(Error::Timeout);
            }
        }
        let deadline = self.io.now_ns().saturating_add(BUDGET_NS);
        for _ in 0..POLL_LIMIT {
            if self.rings.complete().map_err(|error| match error {
                RingError::Completion => Error::Transmit,
                _ => Error::Receive,
            })? {
                if self.rings.counters.tx_completed != TEST_PACKETS as u64
                    || self.rings.counters.rx_packets != TEST_PACKETS as u64
                    || self.rings.counters.tx_bytes != (TEST_PACKETS * packet.len()) as u64
                    || self.rings.counters.rx_bytes != (TEST_PACKETS * packet.len()) as u64
                {
                    return Err(Error::Payload);
                }
                return Ok(());
            }
            if self.io.now_ns() >= deadline {
                break;
            }
            core::hint::spin_loop();
        }
        Err(Error::Timeout)
    }
    #[cfg(any(feature = "boot-smoke-tests", test))]
    pub fn snapshot(&mut self) -> Snapshot {
        let offsets = [
            CTRL, STATUS, MDIC, RCTL, TCTL, RDH, RDT, TDH, TDT, RDBAL, RDBAH, TDBAL, TDBAH,
        ];
        Snapshot {
            registers: offsets.map(|offset| (offset, self.io.read(offset))),
            sequence: self.sequence,
            tx_completed: self.rings.counters.tx_completed,
            rx_packets: self.rings.counters.rx_packets,
            rx_dropped: self.rings.counters.rx_dropped,
        }
    }
    pub fn stop(&mut self) -> Result<(), Error> {
        // An unconfirmed retirement is permanent for this owner. Drop cannot
        // perform another reset or silently reclaim a quarantined allocation.
        if self.quarantined { return Err(Error::Stop); }
        if !self.armed { return Ok(()); }
        self.failed = true;
        let reset_done = reset(&mut self.io, self.chip);
        let mastering_disabled = self.io.bus_master(false);
        // Clear all owned descriptor bases/lengths/heads/tails only after
        // reset, master-off and stopped engines have been observed.
        let pointers_cleared = reset_done && mastering_disabled && clear_ring_registers(&mut self.io);
        let phy_restored = pointers_cleared
            && self.restore_phy.is_none_or(|phy| write_phy(&mut self.io, phy).is_ok());
        if !pointers_cleared || !phy_restored {
            self.quarantined = true;
            self.io.quarantine();
            crate::serial_write("[NET:e1000] DMA quarantined after unconfirmed stop or ring clear\r\n");
            return Err(Error::Stop);
        }
        unsafe { self.rings.retire_after_reset(); }
        self.armed = false;
        self.restore_phy = None;
        crate::serial_write("[NET:e1000] reset, BME off, ring pointers clear; DMA retired\r\n");
        Ok(())
    }
}
impl<R: Registers> Drop for Controller<R> {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
