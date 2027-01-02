use crate::serial::{write_dec, write_hex, write_hex16, write_hex8};
use crate::{hal, serial_write};
use crate::sync::SpinLock;
use core::sync::atomic::{AtomicBool, Ordering};

#[path = "pci/wifi_report.rs"]
mod wifi_report;
pub(crate) use wifi_report::{is_wireless_function, WirelessIdentity};
#[path = "pci/pci_ea.rs"]
mod pci_ea;
#[path = "pci/wifi_resource.rs"]
mod wifi_resource;
pub(crate) use wifi_resource::WirelessResources;

const PCI_CONFIG_ADDRESS: u16 = 0xCF8;
const PCI_CONFIG_DATA: u16 = 0xCFC;
const INVALID_VENDOR: u16 = 0xFFFF;
const MAX_SNAPSHOT_DEVICES: usize = 64;
const PCI_STATUS_CAPABILITIES: u16 = 1 << 4;
const CAP_ID_MSI: u8 = 0x05;
const CAP_ID_MSIX: u8 = 0x11;

const COMMAND_IO_SPACE: u16 = 1 << 0;
const COMMAND_MEMORY_SPACE: u16 = 1 << 1;
const COMMAND_BUS_MASTER: u16 = 1 << 2;

#[derive(Clone, Copy)]
pub struct PciDevice {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class_code: u8,
    pub subclass: u8,
    pub prog_if: u8,
    pub header_type: u8,
    pub interrupt_line: u8,
    pub interrupt_pin: u8,
    pub capabilities: PciCapabilities,
}

#[derive(Clone, Copy)]
pub struct PciCapabilities {
    pub first_pointer: u8,
    pub count: u8,
    pub has_msi: bool,
    pub has_msix: bool,
}

#[derive(Clone, Copy)]
pub struct PciSnapshot {
    pub devices: [Option<PciDevice>; MAX_SNAPSHOT_DEVICES],
    pub total_devices: usize,
    pub stored_devices: usize,
    pub usb_controllers: usize,
    pub network_controllers: usize,
    pub msi_devices: usize,
    pub msix_devices: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PciBar {
    None,
    Io(u32),
    Memory32(u32),
    Memory64(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PciBarInfo {
    pub bar: PciBar,
    pub size: u64,
}

static PCI_SCAN_READY: AtomicBool = AtomicBool::new(false);
struct PciCache {
    devices: [Option<PciDevice>; MAX_SNAPSHOT_DEVICES],
    total_devices: usize,
    stored_devices: usize,
    usb_controllers: usize,
    network_controllers: usize,
    msi_devices: usize,
    msix_devices: usize,
}

static PCI_CACHE: SpinLock<PciCache> = SpinLock::new(PciCache {
    devices: [None; MAX_SNAPSHOT_DEVICES],
    total_devices: 0,
    stored_devices: 0,
    usb_controllers: 0,
    network_controllers: 0,
    msi_devices: 0,
    msix_devices: 0,
});

pub fn init() {
    crate::drivers::registry::register("pci", crate::drivers::registry::DeviceClass::Bus, "pci");
    refresh_cache();

    for_each_device(|dev| {
        if dev.class_code == 0x0C && dev.subclass == 0x03 {
            serial_write("[PCI] USB controller ");
            write_pci_addr(dev);
            serial_write(" prog_if=");
            write_hex8(dev.prog_if);
            serial_write(" vendor=");
            write_hex16(dev.vendor_id);
            serial_write(" device=");
            write_hex16(dev.device_id);
            serial_write("\r\n");
        }
    });

    let snapshot = snapshot();
    serial_write("[PCI] devices detected=");
    write_dec(snapshot.total_devices as u64);
    serial_write(" usb=");
    write_dec(snapshot.usb_controllers as u64);
    serial_write(" net=");
    write_dec(snapshot.network_controllers as u64);
    serial_write(" msi=");
    write_dec(snapshot.msi_devices as u64);
    serial_write(" msix=");
    write_dec(snapshot.msix_devices as u64);
    serial_write("\r\n");
    if snapshot.stored_devices < snapshot.total_devices {
        serial_write("[PCI] diagnostic snapshot truncated; discovery uses complete scan\r\n");
    }
}

pub fn snapshot() -> PciSnapshot {
    cached_snapshot().unwrap_or_else(scan_raw_into_snapshot)
}

/// A diagnostic must not turn an unavailable cache into a PCI scan.
pub(crate) fn cached_snapshot() -> Option<PciSnapshot> {
    if !PCI_SCAN_READY.load(Ordering::Acquire) { return None; }
    let mut snapshot = empty_snapshot();

    {
        let cache = PCI_CACHE.lock();
        snapshot.total_devices = cache.total_devices;
        snapshot.stored_devices = cache.stored_devices;
        snapshot.usb_controllers = cache.usb_controllers;
        snapshot.network_controllers = cache.network_controllers;
        snapshot.msi_devices = cache.msi_devices;
        snapshot.msix_devices = cache.msix_devices;

        let mut index = 0usize;
        while index < cache.stored_devices && index < snapshot.devices.len() {
            snapshot.devices[index] = cache.devices[index];
            index += 1;
        }
    }

    Some(snapshot)
}

/// Recheck one cached wireless identity under the existing config-selection
/// lock. Reads only the fixed type-0 identity/class/header/subsystem dwords.
pub(crate) fn read_wifi_report_identity(dev: PciDevice) -> Option<WirelessIdentity> {
    let mut config = CONFIG.lock();
    wifi_report::read_identity(dev, |offset| config.read(dev.bus, dev.device, dev.function, offset))
}

/// Read-only resource evidence for a separately verified cached function.
/// Recheck identity before reading BARs and again under the same selector
/// lock. No config data mutation or MMIO mapping.
pub(crate) fn read_wifi_report_resources(dev:PciDevice,id:WirelessIdentity)->Option<WirelessResources>{
    let mut config=CONFIG.lock();
    if wifi_report::read_identity(dev,|o|config.read(dev.bus,dev.device,dev.function,o))!=Some(id){return None;}
    let slot=wifi_resource::diagnostic_bar(id);
    let assignment=|config:&mut ConfigPorts|assigned_memory_bar(config,dev,slot).and_then(|(bar,_,_)|match bar{
        PciBar::Memory32(base)=>Some(pci_ea::AssignedMemory{base:u64::from(base),wide:false}),
        PciBar::Memory64(base)=>Some(pci_ea::AssignedMemory{base,wide:true}), _=>None,
    });
    let before=assignment(&mut config);
    let observed=wifi_resource::observe(dev,id,before,|o|config.read(dev.bus,dev.device,dev.function,o))?;
    if assignment(&mut config)!=before || wifi_report::read_identity(dev,|o|config.read(dev.bus,dev.device,dev.function,o))!=Some(id){return None;}
    Some(observed)
}

pub(crate) fn wifi_report_family(id:WirelessIdentity)->&'static str{super::wifi::report_family(id.vendor,id.device,id.subvendor,id.subdevice)}

pub fn refresh_cache() {
    let snapshot = scan_raw_into_snapshot();

    {
        let mut cache = PCI_CACHE.lock();
        cache.devices = snapshot.devices;
        cache.total_devices = snapshot.total_devices;
        cache.stored_devices = snapshot.stored_devices;
        cache.usb_controllers = snapshot.usb_controllers;
        cache.network_controllers = snapshot.network_controllers;
        cache.msi_devices = snapshot.msi_devices;
        cache.msix_devices = snapshot.msix_devices;
    }
    PCI_SCAN_READY.store(true, Ordering::Release);
}

pub fn for_each_device<F: FnMut(PciDevice)>(mut visitor: F) {
    if !PCI_SCAN_READY.load(Ordering::Acquire) {
        scan_raw(visitor);
        return;
    }

    let snapshot = snapshot();
    // The fixed-size snapshot is only a bounded diagnostic/cache fast path.
    // On larger PCIe topologies the device drivers must still see every
    // directly addressable function, including controllers above the cutoff.
    // Rescan once using the existing bounded read-only enumerator; do not hold
    // the cache/config lock across a visitor that may claim its device.
    if snapshot.stored_devices < snapshot.total_devices {
        scan_raw(visitor);
        return;
    }
    for entry in snapshot.devices.iter().take(snapshot.stored_devices) {
        if let Some(dev) = entry {
            visitor(*dev);
        }
    }
}

pub fn scan<F: FnMut(PciDevice)>(mut visitor: F) {
    for_each_device(|dev| visitor(dev));
}

pub fn read_bar(bus: u8, device: u8, function: u8, index: u8) -> u32 {
    if index >= 6 {
        return 0;
    }
    read_config(bus, device, function, 0x10 + index * 4)
}

pub fn read_bar_decoded(dev: PciDevice, index: u8) -> PciBar {
    decode_bar(&mut CONFIG.lock(), dev, index)
}

fn decode_bar(config: &mut ConfigPorts, dev: PciDevice, index: u8) -> PciBar {
    if index >= 6 { return PciBar::None; }
    let raw = config.read(dev.bus, dev.device, dev.function, 0x10 + index * 4);
    if raw == 0 {
        return PciBar::None;
    }

    if (raw & 0x1) != 0 {
        return PciBar::Io(raw & !0x3);
    }

    match raw & 0x6 {
        0x4 if index < 5 => {
            let high = config.read(dev.bus, dev.device, dev.function, 0x10 + (index + 1) * 4) as u64;
            PciBar::Memory64((high << 32) | ((raw & !0xF) as u64))
        }
        _ => PciBar::Memory32(raw & !0xF),
    }
}

/// Read the assigned I/O address of a function without sizing a live BAR.
/// A legacy device may use only its class-defined fixed register header until
/// its reset has completed and PCI mastering is disabled.
pub fn read_assigned_io_bar(dev: PciDevice, index: u8) -> Option<u32> {
    assigned_io_bar(&mut CONFIG.lock(), dev, index)
}

fn assigned_io_bar(config: &mut ConfigPorts, dev: PciDevice, index: u8) -> Option<u32> {
    let offset = low_bar_offset(config, dev, index)?;
    let raw = config.read(dev.bus, dev.device, dev.function, offset);
    (raw != u32::MAX && raw & 3 == 1 && raw & !3 != 0).then_some(raw & !3)
}

/// The legacy I/O equivalent of probe_quiesced_memory_bar. The caller must
/// first reset its controller and establish that no firmware DMA is active.
pub fn probe_quiesced_io_bar(dev: PciDevice, index: u8, expected: u32) -> Option<PciBarInfo> {
    let mut config = CONFIG.lock();
    let address = assigned_io_bar(&mut config, dev, index)?;
    if address != expected { return None; }
    let command = config.read(dev.bus, dev.device, dev.function, 0x04) as u16;
    if command == u16::MAX || command & COMMAND_BUS_MASTER != 0 { return None; }
    let off = command & !(COMMAND_IO_SPACE | COMMAND_MEMORY_SPACE | COMMAND_BUS_MASTER);
    config.command(dev, off);
    if config.read(dev.bus, dev.device, dev.function, 0x04) as u16 != off { return None; }
    let offset = 0x10 + index * 4;
    config.write(dev.bus, dev.device, dev.function, offset, u32::MAX);
    let mask = config.read(dev.bus, dev.device, dev.function, offset);
    config.write(dev.bus, dev.device, dev.function, offset, address | 1);
    if config.read(dev.bus, dev.device, dev.function, offset) != address | 1 { return None; }
    let size = (!(mask & !3)).wrapping_add(1);
    if mask & 3 != 1 || size < 4 || !size.is_power_of_two()
        || address & (size - 1) != 0 || u64::from(address) + u64::from(size) > 1 << 32
    {
        return None;
    }
    config.command(dev, command);
    if config.read(dev.bus, dev.device, dev.function, 0x04) as u16 != command {
        config.command(dev, off);
        return None;
    }
    Some(PciBarInfo { bar: PciBar::Io(address), size: u64::from(size) })
}

/// Decode a firmware-assigned, non-prefetchable endpoint register BAR without
/// modifying configuration. Reject a high half, unsupported type or absent BAR.
/// The result has no size guarantee: callers may use only the mandatory fixed
/// register header of their known controller class to quiesce inherited DMA.
pub fn read_assigned_memory_bar(dev: PciDevice, index: u8) -> Option<PciBar> {
    assigned_memory_bar(&mut CONFIG.lock(), dev, index).map(|(bar, _, _)| bar)
}

fn low_bar_offset(config: &mut ConfigPorts, dev: PciDevice, index: u8) -> Option<u8> {
    if index >= 6 || dev.header_type & 0x7f != 0 { return None; }
    let mut slot = 0;
    while slot < index {
        let raw = config.read(dev.bus, dev.device, dev.function, 0x10 + slot * 4);
        if raw == u32::MAX { return None; }
        slot += if raw & 7 == 4 { 2 } else { 1 };
    }
    (slot == index).then_some(0x10 + index * 4)
}

fn assigned_memory_bar(config: &mut ConfigPorts, dev: PciDevice, index: u8) -> Option<(PciBar, u32, Option<u32>)> {
    let offset = low_bar_offset(config, dev, index)?;
    let low = config.read(dev.bus, dev.device, dev.function, offset);
    if low == u32::MAX || low & 9 != 0 { return None; }
    let (bar, high) = match low & 6 {
        0 => (PciBar::Memory32(low & !15), None),
        4 if index < 5 => {
            let high = config.read(dev.bus, dev.device, dev.function, 0x14 + index * 4);
            let address = (u64::from(high) << 32) | u64::from(low & !15);
            (PciBar::Memory64(address), Some(high))
        }
        _ => return None,
    };
    match bar {
        PciBar::Memory32(0) | PciBar::Memory64(0) => None,
        _ => Some((bar, low, high)),
    }
}

/// Size an already assigned register BAR ONLY after the owning driver has
/// stopped its controller and independently disabled PCI bus mastering.
/// Keep the entire probe under the config lock, verify decode/master-off
/// before the first mask write, and verify exact address restoration before
/// any decode is enabled. Never restore an inherited bus-master bit.
pub fn probe_quiesced_memory_bar(dev: PciDevice, index: u8, expected: PciBar) -> Option<PciBarInfo> {
    let mut config = CONFIG.lock();
    let (bar, low, high) = assigned_memory_bar(&mut config, dev, index)?;
    if bar != expected { return None; }
    let command = config.read(dev.bus, dev.device, dev.function, 0x04) as u16;
    if command == u16::MAX || command & COMMAND_BUS_MASTER != 0 {
        return None;
    }
    let off = command & !(COMMAND_IO_SPACE | COMMAND_MEMORY_SPACE | COMMAND_BUS_MASTER);
    config.command(dev, off);
    if config.read(dev.bus, dev.device, dev.function, 0x04) as u16 != off {
        // Decode disable unconfirmed: never touch any BAR mask.
        return None;
    }
    let offset = 0x10 + index * 4;
    config.write(dev.bus, dev.device, dev.function, offset, u32::MAX);
    if high.is_some() {
        config.write(dev.bus, dev.device, dev.function, offset + 4, u32::MAX);
    }
    let mask_low = config.read(dev.bus, dev.device, dev.function, offset);
    let mask_high = high.map(|_| config.read(dev.bus, dev.device, dev.function, offset + 4));
    if let Some(high) = high {
        config.write(dev.bus, dev.device, dev.function, offset + 4, high);
    }
    config.write(dev.bus, dev.device, dev.function, offset, low);
    if config.read(dev.bus, dev.device, dev.function, offset) != low
        || high.is_some_and(|high| config.read(dev.bus, dev.device, dev.function, offset + 4) != high)
    {
        // Do not decode a possibly relocated resource. Caller stays offline.
        return None;
    }
    let (address, size) = match (bar, mask_high) {
        (PciBar::Memory32(address), None) => (u64::from(address), u64::from((!(mask_low & !15)).wrapping_add(1))),
        (PciBar::Memory64(address), Some(mask_high)) => (address, (!(u64::from(mask_high) << 32 | u64::from(mask_low & !15))).wrapping_add(1)),
        _ => return None,
    };
    if mask_low & 15 != low & 15 || size < 16 || !size.is_power_of_two()
        || address & (size - 1) != 0 || address.checked_add(size).is_none()
    {
        // The original address is intact, but the resource is not trustworthy.
        return None;
    }
    config.command(dev, command);
    if config.read(dev.bus, dev.device, dev.function, 0x04) as u16 != command {
        config.command(dev, off);
        return None;
    }
    Some(PciBarInfo { bar, size })
}

/// Change PCI command bits without acknowledging W1C status, with readback.
/// Never treat an absent config-space response as success.
pub fn set_command_checked(dev: PciDevice, value: u16) -> bool {
    let mut config = CONFIG.lock();
    if config.read(dev.bus, dev.device, dev.function, 0x04) as u16 == u16::MAX { return false; }
    config.command(dev, value);
    config.read(dev.bus, dev.device, dev.function, 0x04) as u16 == value
}

pub fn read_bar_info(dev: PciDevice, index: u8) -> PciBarInfo {
    let mut config = CONFIG.lock();
    let bar = decode_bar(&mut config, dev, index);
    let command = config.read(dev.bus, dev.device, dev.function, 0x04) as u16;
    config.command(dev, command & !(COMMAND_IO_SPACE | COMMAND_MEMORY_SPACE));
    let size = match bar {
        PciBar::None => 0,
        PciBar::Io(_) => size_bar32(&mut config, dev, index, 0xFFFF_FFFC) as u64,
        PciBar::Memory32(_) => size_bar32(&mut config, dev, index, 0xFFFF_FFF0) as u64,
        PciBar::Memory64(_) if index < 5 => size_bar64(&mut config, dev, index),
        PciBar::Memory64(_) => 0,
    };

    config.command(dev, command);
    PciBarInfo { bar, size }
}

pub fn command(dev: PciDevice) -> u16 {
    (read_config(dev.bus, dev.device, dev.function, 0x04) & 0xFFFF) as u16
}

pub fn set_command(dev: PciDevice, value: u16) {
    CONFIG.lock().command(dev, value);
}

/// Check that a polled or legacy INTx driver can claim the device.
pub fn message_interrupts_disabled(dev: PciDevice) -> bool {
    let mut config = CONFIG.lock();
    let mut offset = dev.capabilities.first_pointer;
    let mut occupied = 0u64;
    for _ in 0..48 {
        if offset == 0 { return true; }
        if offset < 0x40 || offset & 3 != 0 || occupied & (1u64 << (offset / 4)) != 0 { return false; }
        let cap = config.read(dev.bus, dev.device, dev.function, offset);
        let Some(span) = checked_capability_span(offset, cap, dev.vendor_id == 0x1af4) else { return false; };
        let enabled = match cap as u8 {
            CAP_ID_MSI => cap & (1 << 16) != 0,
            CAP_ID_MSIX => cap & (1 << 31) != 0,
            _ => false,
        };
        if enabled || occupied & span != 0 { return false; }
        occupied |= span;
        offset = (cap >> 8) as u8;
    }
    offset == 0
}

fn enable_command(dev: PciDevice, bits: u16) {
    let mut config = CONFIG.lock();
    let current = config.read(dev.bus, dev.device, dev.function, 0x04) as u16;
    config.command(dev, current | bits);
}

pub fn enable_mmio_bus_master(dev: PciDevice) {
    enable_command(dev, COMMAND_MEMORY_SPACE | COMMAND_BUS_MASTER);
}

pub fn enable_io_bus_master(dev: PciDevice) {
    enable_command(dev, COMMAND_IO_SPACE | COMMAND_BUS_MASTER);
}

fn scan_raw_into_snapshot() -> PciSnapshot {
    let mut snapshot = empty_snapshot();
    scan_raw(|dev| {
        if snapshot.stored_devices < snapshot.devices.len() {
            snapshot.devices[snapshot.stored_devices] = Some(dev);
            snapshot.stored_devices += 1;
        }
        snapshot.total_devices += 1;
        if dev.class_code == 0x0C && dev.subclass == 0x03 {
            snapshot.usb_controllers += 1;
        }
        if dev.class_code == 0x02 {
            snapshot.network_controllers += 1;
        }
        if dev.capabilities.has_msi {
            snapshot.msi_devices += 1;
        }
        if dev.capabilities.has_msix {
            snapshot.msix_devices += 1;
        }
    });
    snapshot
}

fn scan_raw<F: FnMut(PciDevice)>(mut visitor: F) {
    let mut bus = 0u16;
    while bus <= 255 {
        let mut device = 0u8;
        while device < 32 {
            let ids = read_config(bus as u8, device, 0, 0x00);
            if (ids & 0xFFFF) as u16 == INVALID_VENDOR {
                device += 1;
                continue;
            }

            let header = read_config(bus as u8, device, 0, 0x0C);
            let multifunction = ((header >> 16) & 0x80) != 0;
            let max_function = if multifunction { 8 } else { 1 };
            let mut function = 0u8;
            while function < max_function {
                if let Some(dev) = read_device(bus as u8, device, function) {
                    visitor(dev);
                }
                function += 1;
            }
            device += 1;
        }
        bus += 1;
    }
}

fn read_device(bus: u8, device: u8, function: u8) -> Option<PciDevice> {
    let ids = read_config(bus, device, function, 0x00);
    let vendor_id = (ids & 0xFFFF) as u16;
    if vendor_id == INVALID_VENDOR {
        return None;
    }

    let class = read_config(bus, device, function, 0x08);
    let header = read_config(bus, device, function, 0x0C);
    let irq = read_config(bus, device, function, 0x3C);
    Some(PciDevice {
        bus,
        device,
        function,
        vendor_id,
        device_id: ((ids >> 16) & 0xFFFF) as u16,
        class_code: ((class >> 24) & 0xFF) as u8,
        subclass: ((class >> 16) & 0xFF) as u8,
        prog_if: ((class >> 8) & 0xFF) as u8,
        header_type: ((header >> 16) & 0xFF) as u8,
        interrupt_line: (irq & 0xFF) as u8,
        interrupt_pin: ((irq >> 8) & 0xFF) as u8,
        capabilities: read_capabilities(bus, device, function, vendor_id == 0x1af4),
    })
}

// Both generic scans and message-interrupt admission follow the same checked
// capability spans. In particular a known PCI_CFG data DWORD is never treated
// as another list header; malformed type-5 lengths are rejected for VirtIO.
fn checked_capability_span(pointer: u8, cap: u32, virtio: bool) -> Option<u64> {
    if pointer < 0x40 || pointer & 3 != 0 || cap == u32::MAX { return None; }
    let mut span = 1u64 << (pointer / 4);
    if cap as u8 == 9 {
        let length = ((cap >> 16) & 0xff) as u16;
        let end = u16::from(pointer) + length;
        if length < 4 || end > 256 || (virtio && cap >> 24 == 5 && length < 20) { return None; }
        for slot in u16::from(pointer) / 4..end.div_ceil(4) { span |= 1u64 << slot; }
    }
    Some(span)
}

fn read_capabilities(bus: u8, device: u8, function: u8, virtio: bool) -> PciCapabilities {
    let status = ((read_config(bus, device, function, 0x04) >> 16) & 0xFFFF) as u16;
    if (status & PCI_STATUS_CAPABILITIES) == 0 {
        return empty_capabilities();
    }

    let first_pointer = read_config(bus, device, function, 0x34) as u8;
    let mut pointer = first_pointer;
    let mut occupied = 0u64;
    let mut count = 0u8;
    let mut has_msi = false;
    let mut has_msix = false;

    while pointer >= 0x40 && pointer & 3 == 0 && count < 48 {
        let bit = 1u64 << (pointer / 4);
        if occupied & bit != 0 { break; }
        let cap = read_config(bus, device, function, pointer);
        let Some(span) = checked_capability_span(pointer, cap, virtio) else { break; };
        let id = (cap & 0xFF) as u8;
        let next = (cap >> 8) as u8;
        if occupied & span != 0 { break; }
        occupied |= span;
        if id == CAP_ID_MSI {
            has_msi = true;
        } else if id == CAP_ID_MSIX {
            has_msix = true;
        }

        count += 1;
        if next == 0 || next == pointer {
            break;
        }
        pointer = next;
    }

    PciCapabilities {
        first_pointer,
        count,
        has_msi,
        has_msix,
    }
}

fn size_bar32(config: &mut ConfigPorts, dev: PciDevice, index: u8, mask: u32) -> u32 {
    let offset = 0x10 + index * 4;
    let original = config.read(dev.bus, dev.device, dev.function, offset);
    config.write(dev.bus, dev.device, dev.function, offset, 0xFFFF_FFFF);
    let probe = config.read(dev.bus, dev.device, dev.function, offset);
    config.write(dev.bus, dev.device, dev.function, offset, original);

    let masked = probe & mask;
    if masked == 0 {
        0
    } else {
        (!masked).wrapping_add(1)
    }
}

fn size_bar64(config: &mut ConfigPorts, dev: PciDevice, index: u8) -> u64 {
    let low_offset = 0x10 + index * 4;
    let high_offset = low_offset + 4;
    let original_low = config.read(dev.bus, dev.device, dev.function, low_offset);
    let original_high = config.read(dev.bus, dev.device, dev.function, high_offset);

    config.write(dev.bus, dev.device, dev.function, low_offset, 0xFFFF_FFFF);
    config.write(dev.bus, dev.device, dev.function, high_offset, 0xFFFF_FFFF);
    let probe_low = config.read(dev.bus, dev.device, dev.function, low_offset);
    let probe_high = config.read(dev.bus, dev.device, dev.function, high_offset);
    config.write(
        dev.bus,
        dev.device,
        dev.function,
        high_offset,
        original_high,
    );
    config.write(dev.bus, dev.device, dev.function, low_offset, original_low);

    let masked = ((probe_high as u64) << 32) | ((probe_low & 0xFFFF_FFF0) as u64);
    if masked == 0 {
        0
    } else {
        (!masked).wrapping_add(1)
    }
}

// CF8 selects a register for CFC. Keep the pair and multi-register probes
// under one guard so another CPU cannot redirect a read or observe a probe.
struct ConfigPorts;
static CONFIG: SpinLock<ConfigPorts> = SpinLock::new(ConfigPorts);

impl ConfigPorts {
    fn address(bus: u8, device: u8, function: u8, offset: u8) -> u32 {
        0x8000_0000u32 | ((bus as u32) << 16) | ((device as u32) << 11)
            | ((function as u32) << 8) | ((offset as u32) & 0xFC)
    }
    fn read(&mut self, bus: u8, device: u8, function: u8, offset: u8) -> u32 {
        unsafe {
            hal::hal_outl(PCI_CONFIG_ADDRESS, Self::address(bus, device, function, offset));
            hal::hal_inl(PCI_CONFIG_DATA)
        }
    }
    fn write(&mut self, bus: u8, device: u8, function: u8, offset: u8, value: u32) {
        unsafe {
            hal::hal_outl(PCI_CONFIG_ADDRESS, Self::address(bus, device, function, offset));
            hal::hal_outl(PCI_CONFIG_DATA, value);
        }
    }
    fn command(&mut self, dev: PciDevice, value: u16) {
        // Status shares this dword and is W1C. A command change writes only its
        // low half, preserving pending status instead of acknowledging it.
        unsafe {
            hal::hal_outl(PCI_CONFIG_ADDRESS, Self::address(dev.bus, dev.device, dev.function, 0x04));
            hal::hal_outw(PCI_CONFIG_DATA, value);
        }
    }
}

/// Execute one natural-width access through a validated VirtIO PCI_CFG window.
/// No device BAR is sized, relocated or CPU-mapped. Hold the PCI selector
/// lock across programming, readback and the actual data access; a malformed
/// or unconfirmed selector never touches the data DWORD.
pub(crate) fn virtio_cfg_access(
    dev: PciDevice, access: crate::virtio_pci_caps::ConfigAccess, write: Option<u32>,
) -> Option<u32> {
    let at = access.selector;
    if !(0x40..=0xec).contains(&at) || at & 3 != 0 || access.bar >= 6
        || !matches!(access.width, 1 | 2 | 4)
        || access.offset % u32::from(access.width) != 0
        || access.offset.checked_add(u32::from(access.width)).is_none()
        || write.is_some_and(|v| access.width < 4 && v >= 1u32 << (8 * access.width))
    { return None; }
    let mut config = CONFIG.lock();
    let id = config.read(dev.bus, dev.device, dev.function, 0);
    if id != u32::from(dev.vendor_id) | (u32::from(dev.device_id) << 16)
        || dev.vendor_id != 0x1af4 || !(0x1040..=0x107f).contains(&dev.device_id)
    { return None; }
    let header = config.read(dev.bus, dev.device, dev.function, at);
    if header as u8 != 9 || header >> 24 != 5 || ((header >> 16) & 0xff) < 20
        || usize::from(at) + ((header >> 16) & 0xff) as usize > 256
    { return None; }
    unsafe {
        // cap.bar is an 8-bit field; leave the neighboring reserved bytes alone.
        hal::hal_outl(PCI_CONFIG_ADDRESS, ConfigPorts::address(dev.bus, dev.device, dev.function, at + 4));
        hal::hal_outb(PCI_CONFIG_DATA, access.bar);
    }
    config.write(dev.bus, dev.device, dev.function, at + 8, access.offset);
    config.write(dev.bus, dev.device, dev.function, at + 12, u32::from(access.width));
    if config.read(dev.bus, dev.device, dev.function, at + 4) as u8 != access.bar
        || config.read(dev.bus, dev.device, dev.function, at + 8) != access.offset
        || config.read(dev.bus, dev.device, dev.function, at + 12) != u32::from(access.width)
    { return None; }
    unsafe {
        hal::hal_outl(PCI_CONFIG_ADDRESS, ConfigPorts::address(dev.bus, dev.device, dev.function, at + 16));
        match (access.width, write) {
            (1, Some(v)) => hal::hal_outb(PCI_CONFIG_DATA, v as u8),
            (2, Some(v)) => hal::hal_outw(PCI_CONFIG_DATA, v as u16),
            (4, Some(v)) => hal::hal_outl(PCI_CONFIG_DATA, v),
            (1, None) => return Some(u32::from(hal::hal_inb(PCI_CONFIG_DATA))),
            (2, None) => return Some(u32::from(hal::hal_inw(PCI_CONFIG_DATA))),
            (4, None) => return Some(hal::hal_inl(PCI_CONFIG_DATA)),
            _ => return None,
        }
    }
    Some(0)
}

pub fn read_config(bus: u8, device: u8, function: u8, offset: u8) -> u32 {
    CONFIG.lock().read(bus, device, function, offset)
}

pub fn write_config(bus: u8, device: u8, function: u8, offset: u8, value: u32) {
    CONFIG.lock().write(bus, device, function, offset, value);
}

fn empty_snapshot() -> PciSnapshot {
    PciSnapshot {
        devices: [None; MAX_SNAPSHOT_DEVICES],
        total_devices: 0,
        stored_devices: 0,
        usb_controllers: 0,
        network_controllers: 0,
        msi_devices: 0,
        msix_devices: 0,
    }
}

fn empty_capabilities() -> PciCapabilities {
    PciCapabilities {
        first_pointer: 0,
        count: 0,
        has_msi: false,
        has_msix: false,
    }
}

fn write_pci_addr(dev: PciDevice) {
    write_hex8(dev.bus);
    serial_write(":");
    write_hex8(dev.device);
    serial_write(".");
    write_hex(dev.function as u64, 1);
}
