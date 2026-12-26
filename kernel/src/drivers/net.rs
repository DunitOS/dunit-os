use crate::drivers::pci::{self, PciBar, PciDevice};
use crate::drivers::registry::{self, DeviceClass};
use crate::memory::vmm;
use crate::serial::{write_dec, write_hex, write_hex16, write_hex8, write_mac};
use crate::serial_write;
use crate::sync::SpinLock;

const PCI_CLASS_NETWORK: u8 = 0x02;
#[cfg(feature = "boot-smoke-tests")]
const VENDOR_INTEL: u16 = 0x8086;
const VENDOR_REALTEK: u16 = 0x10ec;
const VENDOR_REDHAT: u16 = 0x1af4;
const PCI_IO_SPACE: u16 = 1;
const PCI_MEMORY_SPACE: u16 = 1 << 1;
const PCI_BUS_MASTER: u16 = 1 << 2;
const PCI_INTX_DISABLE: u16 = 1 << 10;
const E1000_MMIO_BAR_MIN: usize = 0x20000;
// Only the mandatory legacy register header through GCR2 is touched. Actual
// full BAR sizing is deferred until controller reset and BME-off at claim.
const E1000_MMIO_HEADER: usize = 0x6000;
const E1000_STATUS: usize = 0x0008;
const E1000_RAL0: usize = 0x5400;
const E1000_RAH0: usize = 0x5404;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NicKind {
    E1000,
    Rtl8139,
    Rtl8168,
    VirtioNet,
    Unknown,
}

#[derive(Clone, Copy)]
pub struct NicInfo {
    pub pci: PciDevice,
    pub kind: NicKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NetSnapshot {
    pub total_nics: usize,
    pub supported_nics: usize,
    pub mmio_ready_nics: usize,
    pub mac_ready_nics: usize,
}

static NET_SNAPSHOT: SpinLock<NetSnapshot> = SpinLock::new(NetSnapshot {
    total_nics: 0,
    supported_nics: 0,
    mmio_ready_nics: 0,
    mac_ready_nics: 0,
});

pub fn init() {
    packet::clear_discovery();
    let mut index = 0usize;
    let mut total = 0usize;
    let mut supported = 0usize;
    let mut mmio_ready = 0usize;
    let mut mac_ready = 0usize;

    crate::drivers::pci::scan(|dev| {
        if dev.class_code != PCI_CLASS_NETWORK {
            return;
        }

        total += 1;
        let kind = classify_nic(dev);

        serial_write("[NET] pci nic ");
        write_pci_addr(dev);
        serial_write(" vendor=");
        write_hex16(dev.vendor_id);
        serial_write(" device=");
        write_hex16(dev.device_id);
        serial_write(" kind=");
        serial_write(kind_name(kind));
        serial_write("\r\n");

        let probe = probe_nic(dev, kind).and_then(|probe| {
            if pci::message_interrupts_disabled(dev) {
                Ok(probe)
            } else {
                Err(ProbeError::UnsupportedInterrupts)
            }
        });
        let matched = match kind {
            NicKind::E1000 | NicKind::Rtl8139 | NicKind::VirtioNet => true,
            NicKind::Rtl8168 => probe.is_ok(),
            NicKind::Unknown => false,
        };
        if matched {
            supported += 1;
        }
        match probe {
            Ok(probe) => {
                if probe.mac_valid {
                    if let Some(name) = ["net0", "net1", "net2", "net3"].get(index) {
                        registry::register(name, DeviceClass::Network, driver_name(kind));
                        packet::discover(index, dev, kind, probe.mac, probe.link_up);
                        serial_write("[NET] ");
                        serial_write(name);
                        serial_write(" pci=");
                        write_pci_addr(dev);
                        serial_write("\r\n");
                        index += 1;
                    }
                    mac_ready += 1;
                }
                if probe.mmio_ready {
                    mmio_ready += 1;
                }
            }
            Err(error) => {
                serial_write("[NET] probe failed kind=");
                serial_write(kind_name(kind));
                serial_write(" error=");
                serial_write(error.as_str());
                serial_write("\r\n");
            }
        }

    });

    *NET_SNAPSHOT.lock() = NetSnapshot {
        total_nics: total,
        supported_nics: supported,
        mmio_ready_nics: mmio_ready,
        mac_ready_nics: mac_ready,
    };

    if total == 0 {
        serial_write("[NET] no PCI network controller detected\r\n");
    } else {
        serial_write("[NET] discovery ready nics=");
        write_dec(total as u64);
        serial_write(" supported=");
        write_dec(supported as u64);
        serial_write(" mmio-ready=");
        write_dec(mmio_ready as u64);
        serial_write(" mac-ready=");
        write_dec(mac_ready as u64);
        serial_write("\r\n");
    }
}

pub fn snapshot() -> NetSnapshot {
    *NET_SNAPSHOT.lock()
}

fn classify_nic(dev: PciDevice) -> NicKind {
    if (dev.class_code, dev.subclass, dev.prog_if) != (PCI_CLASS_NETWORK, 0, 0) {
        return NicKind::Unknown;
    }
    if e1000::Chip::from_pci(dev.vendor_id, dev.device_id).is_some() {
        return NicKind::E1000;
    }
    match (dev.vendor_id, dev.device_id) {
        (VENDOR_REALTEK, 0x8139) => NicKind::Rtl8139,
        (VENDOR_REALTEK, 0x8168) => NicKind::Rtl8168,
        (VENDOR_REDHAT, 0x1000 | 0x1041) => NicKind::VirtioNet,
        _ => NicKind::Unknown,
    }
}

struct ProbeResult {
    mmio_ready: bool,
    mac_valid: bool,
    mac: [u8; 6],
    link_up: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProbeError {
    Unsupported,
    UnsupportedInterrupts,
    UnsupportedPciMode,
    NoMmioBar,
    NoResetBar,
    MmioMap,
    InvalidRegisters,
    PciOwnership,
}

impl ProbeError {
    fn as_str(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::UnsupportedInterrupts => "unsupported-interrupts",
            Self::UnsupportedPciMode => "unsupported-pci-mode",
            Self::NoMmioBar => "no-mmio-bar",
            Self::NoResetBar => "no-reset-bar",
            Self::MmioMap => "mmio-map",
            Self::InvalidRegisters => "invalid-registers",
            Self::PciOwnership => "unconfirmed-pci-ownership",
        }
    }
}

fn probe_nic(dev: PciDevice, kind: NicKind) -> Result<ProbeResult, ProbeError> {
    let (mac, link_up) = match kind {
        NicKind::E1000 => return probe_e1000(dev),
        NicKind::Rtl8139 => rtl8139::probe(dev),
        NicKind::Rtl8168 => rtl8168::probe(dev),
        NicKind::VirtioNet => virtio_net::probe(dev),
        NicKind::Unknown => return Err(ProbeError::Unsupported),
    }.ok_or(ProbeError::InvalidRegisters)?;
    Ok(ProbeResult { mmio_ready: kind == NicKind::Rtl8168, mac_valid: true, mac, link_up })
}

fn probe_e1000(dev: PciDevice) -> Result<ProbeResult, ProbeError> {
    let chip = e1000::Chip::from_pci(dev.vendor_id, dev.device_id).ok_or(ProbeError::Unsupported)?;
    let registers = MappedRegisters::open(dev)?;
    let mmio_phys = registers.physical;
    let mmio_virt = registers.base;

    let status = read32(mmio_virt, E1000_STATUS);
    if status == u32::MAX {
        return Err(ProbeError::InvalidRegisters);
    }
    if !chip.supports_pci_mode(status) {
        return Err(ProbeError::UnsupportedPciMode);
    }

    let ral = read32(mmio_virt, E1000_RAL0);
    let rah = read32(mmio_virt, E1000_RAH0);
    let mac = [
        ral as u8, (ral >> 8) as u8, (ral >> 16) as u8, (ral >> 24) as u8,
        rah as u8, (rah >> 8) as u8,
    ];
    let mac_valid = rah & (1 << 31) != 0 && mac[0] & 1 == 0 && mac != [0; 6];

    serial_write("[NET:e1000] mmio=");
    write_hex(mmio_phys, 8);
    serial_write(" status=");
    write_hex(status as u64, 8);
    serial_write(" mac=");
    write_mac(ral, rah);
    serial_write("\r\n");

    Ok(ProbeResult {
        mmio_ready: true,
        mac_valid,
        mac,
        link_up: status & 2 != 0,
    })
}

fn assigned_e1000_bar(dev: PciDevice) -> Result<(PciBar, u64), ProbeError> {
    let bar = pci::read_assigned_memory_bar(dev, 0).ok_or(ProbeError::NoMmioBar)?;
    let address = match bar {
        PciBar::Memory32(address) => u64::from(address),
        PciBar::Memory64(address) => address,
        PciBar::Io(_) | PciBar::None => return Err(ProbeError::NoMmioBar),
    };
    // Supported Intel profiles have a naturally aligned 128 KiB minimum
    // register BAR. Before sizing, access only the class-defined header.
    if address == 0 || address & (E1000_MMIO_BAR_MIN as u64 - 1) != 0
        || address.checked_add(E1000_MMIO_HEADER as u64).is_none_or(|end| end > 1 << 52)
    {
        return Err(ProbeError::NoMmioBar);
    }
    Ok((bar, address))
}

fn driver_name(kind: NicKind) -> &'static str {
    match kind {
        NicKind::Rtl8168 => "rtl8168h",
        NicKind::Unknown => "net-discovery",
        NicKind::E1000 | NicKind::Rtl8139 | NicKind::VirtioNet => kind_name(kind),
    }
}

fn kind_name(kind: NicKind) -> &'static str {
    match kind {
        NicKind::E1000 => "e1000",
        NicKind::Rtl8139 => "rtl8139",
        NicKind::Rtl8168 => "rtl8168",
        NicKind::VirtioNet => "virtio-net",
        NicKind::Unknown => "unknown",
    }
}

fn write_pci_addr(dev: PciDevice) {
    write_hex8(dev.bus);
    serial_write(":");
    write_hex8(dev.device);
    serial_write(".");
    write_hex(dev.function as u64, 1);
}

fn read32(base: usize, offset: usize) -> u32 {
    unsafe { core::ptr::read_volatile((base + offset) as *const u32) }
}

use super::dma;
#[path = "net/e1000.rs"]
mod e1000;
#[path = "net/rings.rs"]
mod rings;
#[path = "net/packet.rs"]
pub(crate) mod packet;
#[path = "net/receive.rs"]
mod receive;
#[path = "net/rtl8139.rs"]
mod rtl8139;
#[path = "net/rtl8168.rs"]
mod rtl8168;
#[path = "net/rtl8168_rings.rs"]
mod rtl8168_rings;
#[path = "net/virtio_net.rs"]
mod virtio_net;

struct MappedRegisters {
    base: usize,
    physical: u64,
    assigned: PciBar,
    device: PciDevice,
    original_command: u16,
    reset_port: Option<u16>,
    qemu_legacy: bool,
}
impl MappedRegisters {
    fn open(device: PciDevice) -> Result<Self, ProbeError> {
        // Discovery cannot reset/poll before clock initialization. It must not
        // issue sizing writes or disturb a function with firmware message IRQs.
        if !pci::message_interrupts_disabled(device) {
            return Err(ProbeError::UnsupportedInterrupts);
        }
        let original = pci::command(device);
        if original == u16::MAX { return Err(ProbeError::InvalidRegisters); }
        // Preserve the established discovery contract: never leave ambient
        // firmware mastering on while there is no authorized queue owner.
        let original_command = original & !PCI_BUS_MASTER;
        if !pci::set_command_checked(device, original_command) {
            let _ = pci::set_command_checked(device, original_command & !(PCI_IO_SPACE | PCI_MEMORY_SPACE));
            return Err(ProbeError::PciOwnership);
        }
        if original & (PCI_MEMORY_SPACE | PCI_BUS_MASTER) == PCI_BUS_MASTER {
            return Err(ProbeError::InvalidRegisters);
        }
        let (assigned, physical) = assigned_e1000_bar(device)?;
        let legacy = device.device_id != 0x10d3;
        // QEMU 8254x leaves indexed I/O unimplemented and resets through BAR0.
        let qemu_legacy = legacy
            && pci::read_config(device.bus, device.device, device.function, 0x2c) == 0x1100_1af4;
        let reset_port = if legacy && !qemu_legacy {
            // Legacy hardware reset has a mandatory 8-byte indexed I/O
            // header. No destructive BAR probe precedes the reset itself.
            let port = pci::read_assigned_io_bar(device, 1).ok_or(ProbeError::NoResetBar)?;
            if port & 7 != 0 || !(1..=0xfff8).contains(&port) {
                return Err(ProbeError::NoResetBar);
            }
            Some(port as u16)
        } else {
            None
        };
        if !pci::set_command_checked(device, original_command | PCI_MEMORY_SPACE) {
            return Err(if pci::set_command_checked(device, original_command) {
                ProbeError::InvalidRegisters
            } else { ProbeError::PciOwnership });
        }
        match vmm::map_mmio_region(physical as usize, E1000_MMIO_HEADER) {
            Some(base) => Ok(Self { base, physical, assigned, device, original_command, reset_port, qemu_legacy }),
            None => Err(if pci::set_command_checked(device, original_command) {
                ProbeError::MmioMap
            } else { ProbeError::PciOwnership }),
        }
    }

    fn mask_legacy_irq(&mut self) -> bool {
        let command = pci::command(self.device);
        if command == u16::MAX {
            return false;
        }
        pci::set_command(self.device, command | PCI_INTX_DISABLE);
        let observed = pci::command(self.device);
        if observed == u16::MAX || observed & (PCI_MEMORY_SPACE | PCI_BUS_MASTER) != PCI_MEMORY_SPACE {
            return false;
        }
        // PCI 2.2 devices may leave this bit hardwired to zero. Their MAC
        // interrupt mask stays clear until a validated route is installed.
        self.original_command |= observed & PCI_INTX_DISABLE;
        true
    }
}
impl e1000::Registers for MappedRegisters {
    fn read(&mut self, offset: usize) -> u32 {
        read32(self.base, offset)
    }
    fn write(&mut self, offset: usize, value: u32) {
        unsafe {
            crate::hal::mmio_write32((self.base + offset) as *mut u32, value);
        }
    }
    fn bus_master(&mut self, enabled: bool) -> bool {
        let command = pci::command(self.device);
        if command == u16::MAX {
            return false;
        }
        let requested = if enabled { command | PCI_BUS_MASTER } else { command & !PCI_BUS_MASTER };
        pci::set_command_checked(self.device, requested)
    }
    fn validate_resources(&mut self) -> bool {
        // The driver observed MAC reset and explicitly disabled mastering.
        // On any probe/restore failure, do not re-enable an unverified decode.
        let restore = self.original_command;
        self.original_command &= !(PCI_IO_SPACE | PCI_MEMORY_SPACE | PCI_BUS_MASTER);
        let Some(info) = pci::probe_quiesced_memory_bar(self.device, 0, self.assigned) else { return false; };
        if info.size < E1000_MMIO_BAR_MIN as u64 { return false; }
        if let Some(port) = self.reset_port {
            let Some(info) = pci::probe_quiesced_io_bar(self.device, 1, u32::from(port)) else { return false; };
            if info.size < 8 { return false; }
        }
        self.original_command = restore;
        serial_write("[NET:e1000] verified BAR after reset; BME off\r\n");
        true
    }
    fn quarantine(&mut self) {
        let off = self.original_command & !(PCI_IO_SPACE | PCI_MEMORY_SPACE | PCI_BUS_MASTER);
        // Older PCI 2.2 Intel controllers may have a hardwired-zero PCI INTx
        // mask bit. Disable the decodes and master regardless, preserving the
        // observed mask if supported; the MAC IMC was masked during reset.
        pci::set_command(self.device, off | PCI_INTX_DISABLE);
        let observed = pci::command(self.device);
        self.original_command = off | (observed & PCI_INTX_DISABLE);
        if observed == u16::MAX || observed & (PCI_IO_SPACE | PCI_MEMORY_SPACE | PCI_BUS_MASTER) != 0 {
            serial_write("[NET:e1000] PCI quarantine command unconfirmed\r\n");
        }
    }
    fn reset_legacy(&mut self, value: u32) -> bool {
        if self.qemu_legacy {
            self.write(0, value);
            return true;
        }
        let Some(port) = self.reset_port else { return false };
        let command = pci::command(self.device);
        if command == u16::MAX {
            return false;
        }
        if !pci::set_command_checked(self.device, command | PCI_IO_SPACE) {
            let _ = pci::set_command_checked(self.device, command);
            return false;
        }
        unsafe {
            crate::hal::hal_outl(port, 0);
            crate::hal::hal_outl(port + 4, value);
        }
        pci::set_command_checked(self.device, command)
    }
    fn now_ns(&self) -> u64 {
        crate::clock::monotonic_ns()
    }
}
impl Drop for MappedRegisters {
    fn drop(&mut self) {
        // Never restore ambient firmware DMA without a vetted queue owner.
        if !pci::set_command_checked(self.device, self.original_command) {
            serial_write("[NET:e1000] PCI command cleanup unconfirmed\r\n");
        }
        let _ = vmm::unmap_mmio_region(self.base, E1000_MMIO_HEADER);
    }
}

/// Actual bounded MAC-local packet I/O, not a network service or an IRQ proof.
/// Run after the monotonic clock has been initialized, with no live netd owner.
#[cfg(feature = "boot-smoke-tests")]
pub fn run_packet_smoke() -> bool {
    let mut reference = None;
    pci::for_each_device(|dev| {
        if reference.is_none() && (dev.vendor_id, dev.device_id) == (VENDOR_INTEL, 0x100e) {
            reference = Some(dev);
        }
    });
    let Some(device) = reference else {
        serial_write("[NET-N0] no 82540EM reference; diagnostic skipped\r\n");
        return true;
    };
    let result = (|| {
        let registers = MappedRegisters::open(device).map_err(|_| e1000::Error::Registers)?;
        let (_, before) = crate::memory::pmm::stats_bytes();
        let mut controller = e1000::Controller::start(registers)?;
        let packets = controller.diagnostic();
        if packets.is_err() {
            let state = controller.snapshot();
            serial_write("[NET-N0] diagnostic-state sequence=");
            write_dec(state.sequence as u64);
            serial_write(" tx-completed=");
            write_dec(state.tx_completed);
            serial_write(" rx-packets=");
            write_dec(state.rx_packets);
            serial_write(" rx-dropped=");
            write_dec(state.rx_dropped);
            for (offset, value) in state.registers {
                serial_write(" reg[");
                write_hex(offset as u64, 4);
                serial_write("]=");
                write_hex(value as u64, 8);
            }
            serial_write("\r\n");
        }
        let stopped = controller.stop();
        drop(controller);
        packets?;
        stopped?;
        let (_, after) = crate::memory::pmm::stats_bytes();
        if before != after {
            return Err(e1000::Error::Stop);
        }
        Ok(())
    })();
    match result {
        Ok(()) => {
            serial_write("[NET-N0] e1000 PHY-loopback packets=");
            write_dec(e1000::TEST_PACKETS as u64);
            serial_write(" bytes=");
            write_dec((e1000::TEST_PACKETS * 128) as u64);
            serial_write(" ring-wrap, payload, reset and DMA reclaim OK\r\n");
            true
        }
        Err(reason) => {
            serial_write("[NET-N0] FAIL ");
            serial_write(match reason {
                e1000::Error::Reset => "reset",
                e1000::Error::NoMemory => "no-memory",
                e1000::Error::Registers => "registers",
                e1000::Error::BusMaster => "bus-master",
                e1000::Error::Transmit => "transmit",
                e1000::Error::Receive => "receive",
                e1000::Error::Timeout => "timeout",
                e1000::Error::Payload => "payload",
                e1000::Error::Stop => "stop",
            });
            serial_write("\r\n");
            false
        }
    }
}

#[cfg(feature = "boot-smoke-tests")]
static EXTERNAL: crate::sync::IrqSafeSpinLock<Option<(u8, e1000::Controller<MappedRegisters>)>> =
    crate::sync::IrqSafeSpinLock::new(None);
#[cfg(feature = "boot-smoke-tests")]
static EXTERNAL_USED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Called by HAL before its PIC EOI. An empty cause leaves a shared line
/// unclaimed.
pub fn handle_irq(line: u8) -> bool {
    #[cfg(feature = "boot-smoke-tests")]
    {
        let mut owner = EXTERNAL.lock();
        if let Some((irq, controller)) = owner.as_mut() {
            if *irq == line { return controller.handle_irq(); }
        }
    }
    packet::handle_irq(line)
}

pub(crate) fn service_irqs() {
    packet::service_irqs();
}

pub(crate) fn service_polls() {
    packet::service_polls();
}

/// Refcounted PIC routing lifetime for shared PCI lines 10/11 across multiple NICs.
struct SavedLine {
    refs: u32,
    slave: u8,
    elcr: u8,
}

const PIC_CASCADE_BIT: u8 = 1 << 2;

struct SavedRoutes {
    lines: [Option<SavedLine>; 2],
    cascade_mask: u8,
}

static IRQ_ROUTES: SpinLock<SavedRoutes> = SpinLock::new(SavedRoutes {
    lines: [None, None],
    cascade_mask: 0,
});

struct LegacyRoute {
    line: u8,
}

impl LegacyRoute {
    fn open(line: u8) -> Self {
        let slot = usize::from(line == 11);
        let mut routes = IRQ_ROUTES.lock();
        let _irq = crate::sync::InterruptGuard::new();
        if let Some(saved) = &mut routes.lines[slot] {
            saved.refs += 1;
            return Self { line };
        }
        unsafe {
            let saved = SavedLine {
                refs: 1,
                slave: crate::hal::hal_inb(0xa1),
                elcr: crate::hal::hal_inb(0x4d1),
            };
            crate::hal::hal_outb(0x4d1, saved.elcr | (1 << (line - 8)));
            crate::hal::hal_outb(0xa1, saved.slave & !(1 << (line - 8)));
            // The master PIC cascade is shared by both slave IRQ lines.
            if routes.lines.iter().all(Option::is_none) {
                let master = crate::hal::hal_inb(0x21);
                routes.cascade_mask = master & PIC_CASCADE_BIT;
                crate::hal::hal_outb(0x21, master & !PIC_CASCADE_BIT);
            }
            routes.lines[slot] = Some(saved);
        }
        Self { line }
    }
}

impl Drop for LegacyRoute {
    fn drop(&mut self) {
        let slot = usize::from(self.line == 11);
        let mut routes = IRQ_ROUTES.lock();
        let _irq = crate::sync::InterruptGuard::new();
        let Some(saved) = routes.lines[slot].as_mut() else {
            return;
        };
        if saved.refs > 1 {
            saved.refs -= 1;
            return;
        }
        let saved = routes.lines[slot].take().unwrap();
        unsafe {
            let bit = 1 << (self.line - 8);
            let slave = crate::hal::hal_inb(0xa1);
            let elcr = crate::hal::hal_inb(0x4d1);
            crate::hal::hal_outb(0xa1, (slave & !bit) | (saved.slave & bit));
            crate::hal::hal_outb(0x4d1, (elcr & !bit) | (saved.elcr & bit));
            if routes.lines.iter().all(Option::is_none) {
                let master = crate::hal::hal_inb(0x21);
                crate::hal::hal_outb(0x21, (master & !PIC_CASCADE_BIT) | routes.cascade_mask);
            }
        }
    }
}

#[cfg(feature = "boot-smoke-tests")]
pub fn run_external_smoke() -> bool {
    use core::sync::atomic::Ordering;
    if !crate::sync::interrupts_enabled() || EXTERNAL_USED.swap(true, Ordering::AcqRel) {
        serial_write("[NET-IRQ] FAIL invalid-entry\r\n");
        return false;
    }
    let mut reference = None;
    pci::for_each_device(|dev| {
        if reference.is_none() && (dev.vendor_id, dev.device_id) == (VENDOR_INTEL, 0x100e) {
            reference = Some(dev);
        }
    });
    let Some(device) = reference else {
        serial_write("[NET-IRQ] FAIL no-82540EM\r\n");
        return false;
    };
    if !matches!(device.interrupt_line, 10 | 11) {
        serial_write("[NET-IRQ] FAIL unsupported-INTx-line\r\n");
        return false;
    }
    let (_, before) = crate::memory::pmm::stats_bytes();
    let started = (|| {
        let registers = MappedRegisters::open(device).map_err(|_| e1000::Error::Registers)?;
        // 82540EM uses PCI INTx, not MSI. The scoped mapping restores this bit.
        pci::set_command(device, pci::command(device) & !(1 << 10));
        e1000::Controller::start_external(registers)
    })();
    let controller = match started {
        Ok(controller) => controller,
        Err(_) => { serial_write("[NET-IRQ] FAIL start\r\n"); return false; }
    };
    let ready_at = controller.ready_at();
    // No owner guard crosses HLT. PIT supplies deadline wakeups even if the
    // device never asserts its line. No DD/ICR polling occurs in the runner.
    while crate::clock::monotonic_ns() < ready_at {
        unsafe { core::arch::asm!("sti; hlt", options(nomem, nostack)); }
    }
    *EXTERNAL.lock() = Some((device.interrupt_line, controller));
    EXTERNAL.lock().as_mut().unwrap().1.enable_irq();
    let route = LegacyRoute::open(device.interrupt_line);
    let result = (|| {
        for sequence in 0..e1000::TEST_PACKETS {
            EXTERNAL.lock().as_mut().ok_or(e1000::Error::Stop)?.1.submit_external(sequence)?;
            let deadline = crate::clock::monotonic_ns().saturating_add(500_000_000);
            loop {
                let matched = EXTERNAL.lock().as_mut().ok_or(e1000::Error::Stop)?.1.external_progress(sequence)?;
                if matched { break; }
                if crate::clock::monotonic_ns() >= deadline { return Err(e1000::Error::Timeout); }
                unsafe { core::arch::asm!("sti; hlt", options(nomem, nostack)); }
            }
        }
        let deadline = crate::clock::monotonic_ns().saturating_add(500_000_000);
        loop {
            if EXTERNAL.lock().as_ref().ok_or(e1000::Error::Stop)?.1.external_complete()? { return Ok(()); }
            if crate::clock::monotonic_ns() >= deadline { return Err(e1000::Error::Timeout); }
            unsafe { core::arch::asm!("sti; hlt", options(nomem, nostack)); }
        }
    })();
    // Stop masks NIC causes before resetting and retiring DMA. Taking the
    // owning controller under the IRQ-safe lock excludes in-flight handlers.
    let mut controller = EXTERNAL.lock().take().unwrap().1;
    let deliveries = controller.irq_count();
    let stopped = controller.stop();
    drop(controller);
    drop(route);
    let (_, after) = crate::memory::pmm::stats_bytes();
    if result.is_ok() && stopped.is_ok() && before == after {
        serial_write("[NET-IRQ] e1000 INTx external packets=103 bytes=13184 transformed payload, ring-wrap, reset and DMA reclaim OK irq=");
        write_dec(deliveries);
        serial_write("\r\n");
        true
    } else {
        serial_write("[NET-IRQ] FAIL exchange-or-stop irq=");
        write_dec(deliveries);
        serial_write("\r\n");
        false
    }
}
