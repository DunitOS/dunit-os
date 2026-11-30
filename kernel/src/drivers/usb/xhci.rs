use crate::drivers::pci::{self, PciBar, PciDevice};
use crate::memory::pmm::{get_pmm, PhysicalAddress};
use crate::memory::vmm;
use crate::serial::write_hex;
use crate::serial_write;
use crate::sync::IrqSafeSpinLock;
use core::sync::atomic::{AtomicUsize, Ordering};

const XHCI_PROG_IF: u8 = 0x30;

const CAP_CAPLENGTH: usize = 0x00;
const CAP_HCIVERSION: usize = 0x02;
const CAP_HCSPARAMS1: usize = 0x04;
const CAP_HCSPARAMS2: usize = 0x08;
const CAP_HCCPARAMS1: usize = 0x10;
const CAP_DBOFF: usize = 0x14;
const CAP_RTSOFF: usize = 0x18;

const OP_USBCMD: usize = 0x00;
const OP_USBSTS: usize = 0x04;
const OP_PAGESIZE: usize = 0x08;
const OP_CRCR: usize = 0x18;
const OP_DCBAAP: usize = 0x30;
const OP_CONFIG: usize = 0x38;
const OP_PORTS_BASE: usize = 0x400;
const OP_PORT_STRIDE: usize = 0x10;

const USBCMD_RUN_STOP: u32 = 1 << 0;
const USBCMD_HOST_CONTROLLER_RESET: u32 = 1 << 1;
const USBSTS_HOST_CONTROLLER_HALTED: u32 = 1 << 0;
const USBSTS_CONTROLLER_NOT_READY: u32 = 1 << 11;

const PORTSC_CURRENT_CONNECT_STATUS: u32 = 1 << 0;
const PORTSC_PORT_ENABLED: u32 = 1 << 1;
const PORTSC_PORT_RESET: u32 = 1 << 4;
const PORTSC_PORT_POWER: u32 = 1 << 9;
const PORTSC_CHANGE_BITS: u32 = (1 << 17) | (1 << 18) | (1 << 20) | (1 << 21) | (1 << 22);

const MAX_CONTROLLERS: usize = 4;
const MAX_HID_MICE: usize = 4;
const TIMEOUT_SPINS: usize = 1_000_000;
const XHCI_MMIO_MAP_SIZE: usize = 0x10000;
const PAGE_SIZE: usize = 4096;
const TRB_SIZE: usize = 16;
const TRBS_PER_PAGE: usize = PAGE_SIZE / TRB_SIZE;
const EVENT_RING_TRBS: usize = TRBS_PER_PAGE;

const TRB_TYPE_NORMAL: u32 = 1;
const TRB_TYPE_SETUP_STAGE: u32 = 2;
const TRB_TYPE_DATA_STAGE: u32 = 3;
const TRB_TYPE_STATUS_STAGE: u32 = 4;
const TRB_TYPE_LINK: u32 = 6;
const TRB_TYPE_ENABLE_SLOT_COMMAND: u32 = 9;
const TRB_TYPE_ADDRESS_DEVICE_COMMAND: u32 = 11;
const TRB_TYPE_CONFIGURE_ENDPOINT_COMMAND: u32 = 12;
const TRB_TYPE_EVALUATE_CONTEXT_COMMAND: u32 = 13;
const TRB_TYPE_TRANSFER_EVENT: u32 = 32;
const TRB_TYPE_COMMAND_COMPLETION_EVENT: u32 = 33;

const TRB_CYCLE: u32 = 1 << 0;
const TRB_LINK_TOGGLE_CYCLE: u32 = 1 << 1;
const TRB_ISP: u32 = 1 << 2;
const TRB_IOC: u32 = 1 << 5;
const TRB_IDT: u32 = 1 << 6;
const TRB_DIR_IN: u32 = 1 << 16;

static XHCI_FOUND: AtomicUsize = AtomicUsize::new(0);
static XHCI_INITIALIZED: AtomicUsize = AtomicUsize::new(0);
static XHCI_CONNECTED_PORTS: AtomicUsize = AtomicUsize::new(0);
static XHCI_LAST_ERROR: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy)]
pub struct XhciStatus {
    pub found: usize,
    pub initialized: usize,
    pub connected_ports: usize,
    pub last_error: Option<XhciError>,
}

#[derive(Clone, Copy)]
struct XhciController {
    pci: PciDevice,
    mmio_phys: u64,
    mmio_virt: usize,
    cap_length: usize,
    max_slots: u8,
    max_ports: u8,
    context_size: usize,
    doorbell_offset: u32,
    runtime_offset: u32,
}

#[derive(Clone, Copy)]
struct DmaPage {
    phys: u64,
    virt: usize,
}

#[derive(Clone, Copy)]
struct RingProducer {
    page: DmaPage,
    index: usize,
    cycle: u32,
}

impl RingProducer {
    fn new(page: DmaPage) -> Self {
        zero_page(page);
        write_command_trb(
            page,
            TRBS_PER_PAGE - 1,
            Trb {
                parameter: page.phys,
                status: 0,
                control: trb_type(TRB_TYPE_LINK) | TRB_CYCLE | TRB_LINK_TOGGLE_CYCLE,
            },
        );
        Self {
            page,
            index: 0,
            cycle: 1,
        }
    }

    fn enqueue(&mut self, parameter: u64, status: u32, control_flags: u32) {
        if self.index >= TRBS_PER_PAGE - 1 {
            write_command_trb(
                self.page,
                TRBS_PER_PAGE - 1,
                Trb {
                    parameter: self.page.phys,
                    status: 0,
                    control: trb_type(TRB_TYPE_LINK) | TRB_LINK_TOGGLE_CYCLE | self.cycle,
                },
            );
            self.index = 0;
            self.cycle ^= 1;
        }
        write_command_trb(
            self.page,
            self.index,
            Trb {
                parameter,
                status,
                control: control_flags | self.cycle,
            },
        );
        self.index += 1;
    }
}

#[derive(Clone, Copy)]
struct EventConsumer {
    page: DmaPage,
    interrupter: usize,
    index: usize,
    cycle: u32,
}

impl EventConsumer {
    fn pop(&mut self) -> Option<Trb> {
        let ev = read_event_trb(self.page, self.index);
        if (ev.control & TRB_CYCLE) != self.cycle {
            return None;
        }
        core::sync::atomic::fence(Ordering::Acquire);
        self.index += 1;
        if self.index >= EVENT_RING_TRBS {
            self.index = 0;
            self.cycle ^= 1;
        }
        let next_erdp = self.page.phys + (self.index * TRB_SIZE) as u64;
        write64(self.interrupter, 0x18, next_erdp | (1 << 3));
        Some(ev)
    }

    fn wait_command(&mut self) -> Result<(u8, u8), XhciError> {
        let mut spins = 0usize;
        while spins < TIMEOUT_SPINS {
            if let Some(ev) = self.pop() {
                let ev_type = (ev.control >> 10) & 0x3F;
                if ev_type == TRB_TYPE_COMMAND_COMPLETION_EVENT {
                    let code = ((ev.status >> 24) & 0xFF) as u8;
                    let slot = ((ev.control >> 24) & 0xFF) as u8;
                    if code == 1 {
                        return Ok((slot, code));
                    }
                    return Err(XhciError::CommandFailed);
                }
                continue;
            }
            unsafe {
                core::arch::asm!("pause", options(nomem, nostack, preserves_flags));
            }
            spins += 1;
        }
        Err(XhciError::CommandTimeout)
    }

    fn wait_transfer(&mut self, slot: u8, dci: u8) -> Result<u8, XhciError> {
        let mut spins = 0usize;
        while spins < TIMEOUT_SPINS {
            if let Some(ev) = self.pop() {
                let ev_type = (ev.control >> 10) & 0x3F;
                let ev_slot = ((ev.control >> 24) & 0xFF) as u8;
                let ev_ep = ((ev.control >> 16) & 0x1F) as u8;
                if ev_type == TRB_TYPE_TRANSFER_EVENT && ev_slot == slot && ev_ep == dci {
                    let code = ((ev.status >> 24) & 0xFF) as u8;
                    return Ok(code);
                }
                continue;
            }
            unsafe {
                core::arch::asm!("pause", options(nomem, nostack, preserves_flags));
            }
            spins += 1;
        }
        Err(XhciError::CommandTimeout)
    }
}

#[derive(Clone, Copy)]
enum HidPointerKind {
    BootMouse,
    Report(super::hid_mouse::HidPointerLayout),
}

impl HidPointerKind {
    fn is_absolute(self) -> bool {
        match self {
            HidPointerKind::BootMouse => false,
            HidPointerKind::Report(layout) => layout.is_absolute(),
        }
    }
}

#[derive(Clone, Copy)]
struct HidMouseEndpoint {
    slot_id: u8,
    dci: u8,
    mps: usize,
    ring: RingProducer,
    buf: DmaPage,
    kind: HidPointerKind,
}

struct XhciActive {
    doorbells: usize,
    events: EventConsumer,
    mice: [Option<HidMouseEndpoint>; MAX_HID_MICE],
    mouse_count: usize,
}

struct XhciActiveList {
    controllers: [Option<XhciActive>; MAX_CONTROLLERS],
    count: usize,
}

static ACTIVE_XHCI: IrqSafeSpinLock<XhciActiveList> = IrqSafeSpinLock::new(XhciActiveList {
    controllers: [const { None }; MAX_CONTROLLERS],
    count: 0,
});

#[derive(Clone, Copy)]
struct XhciRings {
    dcbaa: DmaPage,
    cmd: RingProducer,
    events: EventConsumer,
    erst: DmaPage,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct Trb {
    parameter: u64,
    status: u32,
    control: u32,
}

#[derive(Clone, Copy)]
struct MouseEndpointInfo {
    config_value: u8,
    iface_num: u8,
    ep_addr: u8,
    ep_mps: u16,
    ep_interval: u8,
    is_boot_mouse: bool,
    report_desc_len: u16,
}

pub fn init() {
    let mut found = 0usize;
    let mut initialized = 0usize;
    let mut connected_ports = 0usize;
    XHCI_LAST_ERROR.store(0, Ordering::Relaxed);

    pci::scan(|dev| {
        if found >= MAX_CONTROLLERS {
            return;
        }

        if dev.class_code != 0x0C || dev.subclass != 0x03 || dev.prog_if != XHCI_PROG_IF {
            return;
        }

        found += 1;
        if found == 1 {
            crate::drivers::registry::register(
                "xhci0",
                crate::drivers::registry::DeviceClass::UsbController,
                "xhci",
            );
        }
        serial_write("[USB:xHCI] controller ");
        write_pci_addr(dev);
        serial_write(" vendor=");
        write_hex(dev.vendor_id as u64, 4);
        serial_write(" device=");
        write_hex(dev.device_id as u64, 4);
        serial_write("\r\n");

        match bring_up_controller(dev) {
            Ok(controller) => {
                initialized += 1;
                log_controller(controller);
                connected_ports += log_ports(controller);
                match setup_and_enumerate(controller) {
                    Ok(Some(active)) => {
                        let mice = active.mouse_count;
                        let mut guard = ACTIVE_XHCI.lock();
                        if guard.count < MAX_CONTROLLERS {
                            let idx = guard.count;
                            guard.controllers[idx] = Some(active);
                            guard.count += 1;
                            serial_write("[USB:xHCI] polling active hid_mice=");
                            write_dec(mice);
                            serial_write("\r\n");
                        } else {
                            let _ =
                                vmm::unmap_mmio_region(controller.mmio_virt, XHCI_MMIO_MAP_SIZE);
                        }
                    }
                    Ok(None) => {
                        // Halt idle xHCI so QEMU keeps routing relative input to PS/2.
                        let op = controller.mmio_virt + controller.cap_length;
                        let _ = halt_controller(op);
                        let _ = vmm::unmap_mmio_region(controller.mmio_virt, XHCI_MMIO_MAP_SIZE);
                    }
                    Err(error) => {
                        serial_write("[USB:xHCI] command path failed: ");
                        serial_write(error.as_str());
                        serial_write("\r\n");
                        let op = controller.mmio_virt + controller.cap_length;
                        let _ = halt_controller(op);
                        let _ = vmm::unmap_mmio_region(controller.mmio_virt, XHCI_MMIO_MAP_SIZE);
                    }
                }
            }
            Err(error) => {
                XHCI_LAST_ERROR.store(error.code(), Ordering::Relaxed);
                serial_write("[USB:xHCI] init failed: ");
                serial_write(error.as_str());
                serial_write("\r\n");
            }
        }
    });

    serial_write("[USB:xHCI] controllers found=");
    write_dec(found);
    serial_write(" initialized=");
    write_dec(initialized);
    serial_write("\r\n");

    XHCI_FOUND.store(found, Ordering::Relaxed);
    XHCI_INITIALIZED.store(initialized, Ordering::Relaxed);
    XHCI_CONNECTED_PORTS.store(connected_ports, Ordering::Relaxed);
}

pub fn poll() {
    let Some(mut guard) = ACTIVE_XHCI.try_lock() else {
        return;
    };
    let count = guard.count;
    for idx in 0..count {
        let Some(ctrl) = guard.controllers[idx].as_mut() else {
            continue;
        };
        let mut drained = 0usize;
        while drained < 32 {
            let Some(ev) = ctrl.events.pop() else {
                break;
            };
            drained += 1;
            let ev_type = (ev.control >> 10) & 0x3F;
            if ev_type != TRB_TYPE_TRANSFER_EVENT {
                continue;
            }
            let code = ((ev.status >> 24) & 0xFF) as u8;
            let slot_id = ((ev.control >> 24) & 0xFF) as u8;
            let dci = ((ev.control >> 16) & 0x1F) as u8;
            let residual = (ev.status & 0x00FF_FFFF) as usize;
            let doorbells = ctrl.doorbells;
            for mouse_slot in ctrl.mice.iter_mut() {
                let Some(mouse) = mouse_slot.as_mut() else {
                    continue;
                };
                if mouse.slot_id != slot_id || mouse.dci != dci {
                    continue;
                }
                if code == 1 || code == 13 {
                    let xferred = mouse.mps.saturating_sub(residual).min(64);
                    if xferred >= 3 {
                        let mut pkt = [0u8; 64];
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                mouse.buf.virt as *const u8,
                                pkt.as_mut_ptr(),
                                xferred,
                            );
                        }
                        match mouse.kind {
                            HidPointerKind::BootMouse => {
                                super::hid_mouse::handle_boot_mouse_packet(&pkt[..xferred]);
                            }
                            HidPointerKind::Report(ref layout) => {
                                super::hid_mouse::handle_hid_pointer_packet(
                                    layout,
                                    &pkt[..xferred],
                                );
                            }
                        }
                    }
                }
                if code != 26 {
                    mouse.ring.enqueue(
                        mouse.buf.phys,
                        mouse.mps as u32,
                        trb_type(TRB_TYPE_NORMAL) | TRB_IOC | TRB_ISP,
                    );
                    core::sync::atomic::fence(Ordering::Release);
                    ring_doorbell(doorbells, mouse.slot_id as usize, mouse.dci as u32);
                }
                break;
            }
        }
    }
}

pub fn status() -> XhciStatus {
    XhciStatus {
        found: XHCI_FOUND.load(Ordering::Relaxed),
        initialized: XHCI_INITIALIZED.load(Ordering::Relaxed),
        connected_ports: XHCI_CONNECTED_PORTS.load(Ordering::Relaxed),
        last_error: XhciError::from_code(XHCI_LAST_ERROR.load(Ordering::Relaxed)),
    }
}

fn bring_up_controller(dev: PciDevice) -> Result<XhciController, XhciError> {
    pci::enable_mmio_bus_master(dev);

    let mmio_phys = find_xhci_mmio_bar(dev)?;

    let mmio_virt =
        vmm::map_mmio_region(mmio_phys as usize, XHCI_MMIO_MAP_SIZE).ok_or(XhciError::MmioMap)?;
    let result = (|| {
        let cap_length = read8(mmio_virt, CAP_CAPLENGTH) as usize;
        if cap_length < 0x20 || cap_length > 0x100 {
            return Err(XhciError::BadCapabilityLength);
        }

        let raw_version = read16(mmio_virt, CAP_HCIVERSION);
        let version = normalize_hci_version(raw_version);
        let hcsparams1 = read32(mmio_virt, CAP_HCSPARAMS1);
        let hcsparams2 = read32(mmio_virt, CAP_HCSPARAMS2);
        let hccparams1 = read32(mmio_virt, CAP_HCCPARAMS1);
        let max_slots = (hcsparams1 & 0xFF) as u8;
        let max_ports = ((hcsparams1 >> 24) & 0xFF) as u8;
        let context_size = if (hccparams1 & (1 << 2)) != 0 { 64 } else { 32 };
        if version < 0x0090 && !hcsparams_look_valid(hcsparams1) {
            serial_write("[USB:xHCI] unsupported version raw=");
            write_hex(raw_version as u64, 4);
            serial_write(" normalized=");
            write_hex(version as u64, 4);
            serial_write("\r\n");
            return Err(XhciError::UnsupportedVersion);
        }
        if version < 0x0090 {
            serial_write("[USB:xHCI] version register is non-standard raw=");
            write_hex(raw_version as u64, 4);
            serial_write("; continuing because HCSPARAMS1 is plausible\r\n");
        }

        let doorbell_offset = read32(mmio_virt, CAP_DBOFF) & !0x3;
        let runtime_offset = read32(mmio_virt, CAP_RTSOFF) & !0x1F;

        serial_write("[USB:xHCI] version=");
        write_hex(version as u64, 4);
        if raw_version != version {
            serial_write(" raw=");
            write_hex(raw_version as u64, 4);
        }
        serial_write(" hcs1=");
        write_hex(hcsparams1 as u64, 8);
        serial_write(" hcs2=");
        write_hex(hcsparams2 as u64, 8);
        serial_write(" hcc1=");
        write_hex(hccparams1 as u64, 8);
        serial_write("\r\n");

        let op = mmio_virt + cap_length;
        halt_controller(op)?;
        reset_controller(op)?;

        if max_slots != 0 {
            write32(op, OP_CONFIG, max_slots as u32);
        }

        Ok(XhciController {
            pci: dev,
            mmio_phys,
            mmio_virt,
            cap_length,
            max_slots,
            max_ports,
            context_size,
            doorbell_offset,
            runtime_offset,
        })
    })();
    if result.is_err() {
        let _ = vmm::unmap_mmio_region(mmio_virt, XHCI_MMIO_MAP_SIZE);
    }
    result
}

fn find_xhci_mmio_bar(dev: PciDevice) -> Result<u64, XhciError> {
    let mut index = 0u8;
    while index < 6 {
        let raw = pci::read_bar(dev.bus, dev.device, dev.function, index);
        let decoded = pci::read_bar_decoded(dev, index);
        serial_write("[USB:xHCI] BAR");
        write_dec(index as usize);
        serial_write(" raw=");
        write_hex(raw as u64, 8);
        serial_write(" ");

        match decoded {
            PciBar::Memory64(addr) if addr != 0 => {
                serial_write("mem64=");
                write_hex(addr, 16);
                serial_write("\r\n");
                if mmio_bar_looks_like_xhci(addr) {
                    return Ok(addr);
                }
                index += 2;
                continue;
            }
            PciBar::Memory32(addr) if addr != 0 => {
                serial_write("mem32=");
                write_hex(addr as u64, 8);
                serial_write("\r\n");
                if mmio_bar_looks_like_xhci(addr as u64) {
                    return Ok(addr as u64);
                }
            }
            PciBar::Io(addr) => {
                serial_write("io=");
                write_hex(addr as u64, 8);
                serial_write("\r\n");
            }
            PciBar::None | PciBar::Memory32(_) | PciBar::Memory64(_) => {
                serial_write("none\r\n");
            }
        }

        index += 1;
    }

    Err(XhciError::NoMmioBar)
}

fn mmio_bar_looks_like_xhci(phys: u64) -> bool {
    let Some(virt) = vmm::map_mmio_region(phys as usize, 0x1000) else {
        return false;
    };
    let cap_length = read8(virt, CAP_CAPLENGTH);
    let raw_version = read16(virt, CAP_HCIVERSION);
    let version = normalize_hci_version(raw_version);
    serial_write("[USB:xHCI] BAR probe cap=");
    write_hex(cap_length as u64, 2);
    serial_write(" version=");
    write_hex(raw_version as u64, 4);
    if raw_version != version {
        serial_write(" normalized=");
        write_hex(version as u64, 4);
    }
    let hcsparams1 = read32(virt, CAP_HCSPARAMS1);
    serial_write(" hcs1=");
    write_hex(hcsparams1 as u64, 8);
    serial_write("\r\n");

    let valid = (cap_length as usize) >= 0x20
        && (cap_length as usize) <= 0x100
        && (version >= 0x0090 || hcsparams_look_valid(hcsparams1));
    let _ = vmm::unmap_mmio_region(virt, 0x1000);
    valid
}

fn hcsparams_look_valid(hcsparams1: u32) -> bool {
    let max_slots = hcsparams1 & 0xFF;
    let max_ports = (hcsparams1 >> 24) & 0xFF;
    max_slots > 0 && max_ports > 0 && max_ports <= 0x7F
}

fn normalize_hci_version(raw: u16) -> u16 {
    if raw < 0x0090 {
        let swapped = raw.swap_bytes();
        if swapped >= 0x0090 {
            return swapped;
        }
    }
    raw
}

fn halt_controller(op: usize) -> Result<(), XhciError> {
    let command = read32(op, OP_USBCMD);
    if (command & USBCMD_RUN_STOP) != 0 {
        write32(op, OP_USBCMD, command & !USBCMD_RUN_STOP);
    }

    wait_until(
        || (read32(op, OP_USBSTS) & USBSTS_HOST_CONTROLLER_HALTED) != 0,
        XhciError::HaltTimeout,
    )
}

fn reset_controller(op: usize) -> Result<(), XhciError> {
    let command = read32(op, OP_USBCMD);
    write32(op, OP_USBCMD, command | USBCMD_HOST_CONTROLLER_RESET);

    wait_until(
        || (read32(op, OP_USBCMD) & USBCMD_HOST_CONTROLLER_RESET) == 0,
        XhciError::ResetTimeout,
    )?;
    wait_until(
        || (read32(op, OP_USBSTS) & USBSTS_CONTROLLER_NOT_READY) == 0,
        XhciError::NotReadyTimeout,
    )
}

fn log_controller(controller: XhciController) {
    let op = controller.mmio_virt + controller.cap_length;
    serial_write("[USB:xHCI] ready ");
    write_pci_addr(controller.pci);
    serial_write(" mmio=");
    write_hex(controller.mmio_phys, 16);
    serial_write(" cap=");
    write_dec(controller.cap_length);
    serial_write(" slots=");
    write_dec(controller.max_slots as usize);
    serial_write(" ports=");
    write_dec(controller.max_ports as usize);
    serial_write(" pagesize=");
    write_hex(read32(op, OP_PAGESIZE) as u64, 8);
    serial_write(" dboff=");
    write_hex(controller.doorbell_offset as u64, 8);
    serial_write(" rtsoff=");
    write_hex(controller.runtime_offset as u64, 8);
    serial_write("\r\n");
}

fn log_ports(controller: XhciController) -> usize {
    let op = controller.mmio_virt + controller.cap_length;
    let ports = (controller.max_ports as usize).min(32);

    let mut connected = 0usize;
    let mut port_index = 0usize;
    while port_index < ports {
        let portsc_offset = OP_PORTS_BASE + port_index * OP_PORT_STRIDE;
        let mut portsc = read32(op, portsc_offset);

        if (portsc & PORTSC_PORT_POWER) == 0 {
            write32(
                op,
                portsc_offset,
                (portsc & !PORTSC_CHANGE_BITS) | PORTSC_PORT_POWER,
            );
            portsc = read32(op, portsc_offset);
        }

        if (portsc & PORTSC_CURRENT_CONNECT_STATUS) != 0 {
            connected += 1;
            serial_write("[USB:xHCI] port ");
            write_dec(port_index + 1);
            serial_write(" connected enabled=");
            serial_write(if (portsc & PORTSC_PORT_ENABLED) != 0 {
                "yes"
            } else {
                "no"
            });
            serial_write(" speed=");
            write_dec(((portsc >> 10) & 0xF) as usize);
            serial_write(" portsc=");
            write_hex(portsc as u64, 8);
            serial_write("\r\n");
        }

        port_index += 1;
    }

    serial_write("[USB:xHCI] connected ports=");
    write_dec(connected);
    serial_write("\r\n");
    connected
}

fn setup_and_enumerate(controller: XhciController) -> Result<Option<XhciActive>, XhciError> {
    let op = controller.mmio_virt + controller.cap_length;
    let runtime = controller.mmio_virt + controller.runtime_offset as usize;
    let doorbells = controller.mmio_virt + controller.doorbell_offset as usize;
    let interrupter = runtime + 0x20;

    let mut rings = allocate_rings(interrupter)?;
    initialize_rings(&rings);

    write64(op, OP_DCBAAP, rings.dcbaa.phys);
    write64(op, OP_CRCR, rings.cmd.page.phys | 1);

    write32(interrupter, 0x00, read32(interrupter, 0x00) | 0x3);
    write32(interrupter, 0x08, 1);
    write64(interrupter, 0x10, rings.erst.phys);
    write64(interrupter, 0x18, rings.events.page.phys | (1 << 3));

    let command = read32(op, OP_USBCMD);
    write32(op, OP_USBCMD, command | USBCMD_RUN_STOP);
    wait_until(
        || (read32(op, OP_USBSTS) & USBSTS_HOST_CONTROLLER_HALTED) == 0,
        XhciError::RunTimeout,
    )?;

    let mut mice = [None; MAX_HID_MICE];
    let mut mouse_count = 0usize;
    let ports = (controller.max_ports as usize).min(32);

    for port_idx in 0..ports {
        let portsc_off = OP_PORTS_BASE + port_idx * OP_PORT_STRIDE;
        let portsc = read32(op, portsc_off);
        if (portsc & PORTSC_CURRENT_CONNECT_STATUS) == 0 {
            continue;
        }
        let Ok(speed) = reset_port(op, portsc_off) else {
            continue;
        };
        if mouse_count >= MAX_HID_MICE {
            continue;
        }
        if let Ok(Some(ep)) = configure_hid_mouse_on_port(
            controller,
            doorbells,
            &mut rings,
            port_idx as u8 + 1,
            speed,
        ) {
            serial_write(if ep.kind.is_absolute() {
                "[USB:xHCI] HID tablet bound port="
            } else {
                "[USB:xHCI] HID mouse bound port="
            });
            write_dec(port_idx + 1);
            serial_write(" slot=");
            write_dec(ep.slot_id as usize);
            serial_write(" dci=");
            write_dec(ep.dci as usize);
            serial_write(" mps=");
            write_dec(ep.mps);
            serial_write("\r\n");
            mice[mouse_count] = Some(ep);
            mouse_count += 1;
        }
    }

    if mouse_count == 0 {
        return Ok(None);
    }

    let any_abs = mice
        .iter()
        .flatten()
        .any(|ep| ep.kind.is_absolute());
    crate::input::set_mouse_relative_source(!any_abs);

    Ok(Some(XhciActive {
        doorbells,
        events: rings.events,
        mice,
        mouse_count,
    }))
}

fn reset_port(op: usize, portsc_off: usize) -> Result<u8, XhciError> {
    let cur = read32(op, portsc_off);
    write32(
        op,
        portsc_off,
        (cur & PORTSC_PORT_POWER) | PORTSC_CHANGE_BITS | PORTSC_PORT_RESET,
    );
    wait_until(
        || {
            let v = read32(op, portsc_off);
            (v & PORTSC_PORT_RESET) == 0 && (v & PORTSC_PORT_ENABLED) != 0
        },
        XhciError::ResetTimeout,
    )?;
    let post = read32(op, portsc_off);
    write32(op, portsc_off, (post & PORTSC_PORT_POWER) | PORTSC_CHANGE_BITS);
    let speed = ((post >> 10) & 0xF) as u8;
    if speed == 0 {
        return Err(XhciError::CommandFailed);
    }
    Ok(speed)
}

fn send_command(
    doorbells: usize,
    rings: &mut XhciRings,
    parameter: u64,
    status: u32,
    control_flags: u32,
) -> Result<u8, XhciError> {
    rings.cmd.enqueue(parameter, status, control_flags);
    core::sync::atomic::fence(Ordering::Release);
    ring_doorbell(doorbells, 0, 0);
    let (slot, _) = rings.events.wait_command()?;
    Ok(slot)
}

fn control_transfer(
    doorbells: usize,
    rings: &mut XhciRings,
    slot_id: u8,
    ep0: &mut RingProducer,
    setup: [u8; 8],
    data_buf: Option<DmaPage>,
    data_len: u16,
) -> Result<u8, XhciError> {
    let trt = if data_len > 0 { 3u32 << 16 } else { 0 };
    ep0.enqueue(
        u64::from_le_bytes(setup),
        8,
        trb_type(TRB_TYPE_SETUP_STAGE) | TRB_IDT | trt,
    );
    if data_len > 0 {
        let buf = data_buf.ok_or(XhciError::CommandFailed)?;
        ep0.enqueue(
            buf.phys,
            data_len as u32,
            trb_type(TRB_TYPE_DATA_STAGE) | TRB_DIR_IN,
        );
    }
    let status_dir = if data_len > 0 { 0 } else { TRB_DIR_IN };
    ep0.enqueue(
        0,
        0,
        trb_type(TRB_TYPE_STATUS_STAGE) | TRB_IOC | status_dir,
    );
    core::sync::atomic::fence(Ordering::Release);
    ring_doorbell(doorbells, slot_id as usize, 1);
    rings.events.wait_transfer(slot_id, 1)
}

fn configure_hid_mouse_on_port(
    controller: XhciController,
    doorbells: usize,
    rings: &mut XhciRings,
    port_num: u8,
    speed: u8,
) -> Result<Option<HidMouseEndpoint>, XhciError> {
    let slot_id = send_command(doorbells, rings, 0, 0, trb_type(TRB_TYPE_ENABLE_SLOT_COMMAND))?;
    if slot_id == 0 || slot_id > controller.max_slots {
        return Err(XhciError::CommandFailed);
    }
    serial_write("[USB:xHCI] Enable Slot completed slot=");
    write_dec(slot_id as usize);
    serial_write("\r\n");

    let out_ctx = alloc_dma_page()?;
    let in_ctx = alloc_dma_page()?;
    let mut ep0 = RingProducer::new(alloc_dma_page()?);
    let data_buf = alloc_dma_page()?;

    write64(rings.dcbaa.virt, (slot_id as usize) * 8, out_ctx.phys);

    let init_mps: u32 = match speed {
        1 | 2 => 8,
        3 => 64,
        _ => 512,
    };
    let csz = controller.context_size;

    // Input Control Context + Slot Context + EP0 Context.
    zero_page(in_ctx);
    write32(in_ctx.virt, 4, (1 << 0) | (1 << 1));
    write32(in_ctx.virt + csz, 0, ((speed as u32) << 20) | (1 << 27));
    write32(in_ctx.virt + csz, 4, (port_num as u32) << 16);

    let ep0_off = in_ctx.virt + 2 * csz;
    write32(ep0_off, 4, (3 << 1) | (4 << 3) | (init_mps << 16));
    write64(ep0_off, 8, ep0.page.phys | 1);
    write32(ep0_off, 16, 8);

    send_command(
        doorbells,
        rings,
        in_ctx.phys,
        0,
        trb_type(TRB_TYPE_ADDRESS_DEVICE_COMMAND) | ((slot_id as u32) << 24),
    )?;

    // Read first 8 bytes of Device Descriptor to learn exact bMaxPacketSize0.
    zero_page(data_buf);
    let code = control_transfer(
        doorbells,
        rings,
        slot_id,
        &mut ep0,
        [0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 8, 0],
        Some(data_buf),
        8,
    )?;
    if code != 1 && code != 13 {
        return Ok(None);
    }
    let dev_mps0 = read8(data_buf.virt, 7) as u32;
    if dev_mps0 >= 8 && dev_mps0 != init_mps {
        zero_page(in_ctx);
        write32(in_ctx.virt, 4, 1 << 1);
        write32(in_ctx.virt + 2 * csz, 4, (3 << 1) | (4 << 3) | (dev_mps0 << 16));
        write64(in_ctx.virt + 2 * csz, 8, ep0.page.phys | 1);
        write32(in_ctx.virt + 2 * csz, 16, 8);
        let _ = send_command(
            doorbells,
            rings,
            in_ctx.phys,
            0,
            trb_type(TRB_TYPE_EVALUATE_CONTEXT_COMMAND) | ((slot_id as u32) << 24),
        );
    }

    // Fetch Configuration Descriptor header (9 bytes) then full tree.
    zero_page(data_buf);
    let code = control_transfer(
        doorbells,
        rings,
        slot_id,
        &mut ep0,
        [0x80, 0x06, 0x00, 0x02, 0x00, 0x00, 9, 0],
        Some(data_buf),
        9,
    )?;
    if code != 1 && code != 13 {
        return Ok(None);
    }
    let total_len = (read16(data_buf.virt, 2) as usize).min(256);
    if total_len < 9 {
        return Ok(None);
    }
    zero_page(data_buf);
    let code = control_transfer(
        doorbells,
        rings,
        slot_id,
        &mut ep0,
        [0x80, 0x06, 0x00, 0x02, 0x00, 0x00, total_len as u8, (total_len >> 8) as u8],
        Some(data_buf),
        total_len as u16,
    )?;
    if code != 1 && code != 13 {
        return Ok(None);
    }

    let mut desc = [0u8; 256];
    unsafe {
        core::ptr::copy_nonoverlapping(data_buf.virt as *const u8, desc.as_mut_ptr(), total_len);
    }
    let Some(mouse_ep) = parse_hid_boot_mouse(&desc[..total_len]) else {
        return Ok(None);
    };

    // SET_CONFIGURATION(config_value)
    let code = control_transfer(
        doorbells,
        rings,
        slot_id,
        &mut ep0,
        [0x00, 0x09, mouse_ep.config_value, 0, 0, 0, 0, 0],
        None,
        0,
    )?;
    if code != 1 {
        return Ok(None);
    }

    // SET_PROTOCOL(Boot = 0) only on Boot Mouse; report-protocol pointers
    // (such as usb-tablet) keep their Report Descriptor layout.
    let kind = if mouse_ep.is_boot_mouse {
        let _ = control_transfer(
            doorbells,
            rings,
            slot_id,
            &mut ep0,
            [0x21, 0x0B, 0x00, 0x00, mouse_ep.iface_num, 0, 0, 0],
            None,
            0,
        );
        HidPointerKind::BootMouse
    } else {
        let rep_len = (mouse_ep.report_desc_len as usize).min(512);
        if rep_len < 6 {
            return Ok(None);
        }
        zero_page(data_buf);
        let code = control_transfer(
            doorbells,
            rings,
            slot_id,
            &mut ep0,
            [
                0x81,
                0x06,
                0x00,
                0x22,
                mouse_ep.iface_num,
                0,
                rep_len as u8,
                (rep_len >> 8) as u8,
            ],
            Some(data_buf),
            rep_len as u16,
        )?;
        if code != 1 && code != 13 {
            return Ok(None);
        }
        let mut rdesc = [0u8; 512];
        unsafe {
            core::ptr::copy_nonoverlapping(data_buf.virt as *const u8, rdesc.as_mut_ptr(), rep_len);
        }
        let Some(layout) = super::hid_mouse::parse_hid_pointer_report(&rdesc[..rep_len]) else {
            return Ok(None);
        };
        HidPointerKind::Report(layout)
    };
    // SET_IDLE(0) — optional; ignore stalls cleanly.
    let _ = control_transfer(
        doorbells,
        rings,
        slot_id,
        &mut ep0,
        [0x21, 0x0A, 0x00, 0x00, mouse_ep.iface_num, 0, 0, 0],
        None,
        0,
    );

    let ep_num = mouse_ep.ep_addr & 0x0F;
    if ep_num == 0 || ep_num > 15 {
        return Ok(None);
    }
    let dci = ep_num * 2 + 1;
    let mps = (mouse_ep.ep_mps as usize).clamp(3, 64);

    let mut intr_ring = RingProducer::new(alloc_dma_page()?);
    let intr_buf = alloc_dma_page()?;

    zero_page(in_ctx);
    write32(in_ctx.virt, 4, (1 << 0) | (1 << dci));
    // Copy current Slot Context from out_ctx and bump Context Entries to dci.
    unsafe {
        core::ptr::copy_nonoverlapping(out_ctx.virt as *const u8, (in_ctx.virt + csz) as *mut u8, csz);
    }
    let slot_dw0 = read32(in_ctx.virt + csz, 0);
    let cur_entries = (slot_dw0 >> 27) & 0x1F;
    let new_entries = cur_entries.max(dci as u32);
    write32(in_ctx.virt + csz, 0, (slot_dw0 & !(0x1F << 27)) | (new_entries << 27));

    let interval = compute_xhci_interval(speed, mouse_ep.ep_interval);
    let ep_off = in_ctx.virt + (1 + dci as usize) * csz;
    write32(ep_off, 0, (interval as u32) << 16);
    write32(ep_off, 4, (3 << 1) | (7 << 3) | ((mps as u32) << 16));
    write64(ep_off, 8, intr_ring.page.phys | 1);
    write32(ep_off, 16, (mps as u32) | ((mps as u32) << 16));

    send_command(
        doorbells,
        rings,
        in_ctx.phys,
        0,
        trb_type(TRB_TYPE_CONFIGURE_ENDPOINT_COMMAND) | ((slot_id as u32) << 24),
    )?;

    intr_ring.enqueue(
        intr_buf.phys,
        mps as u32,
        trb_type(TRB_TYPE_NORMAL) | TRB_IOC | TRB_ISP,
    );
    core::sync::atomic::fence(Ordering::Release);
    ring_doorbell(doorbells, slot_id as usize, dci as u32);

    Ok(Some(HidMouseEndpoint {
        slot_id,
        dci,
        mps,
        ring: intr_ring,
        buf: intr_buf,
        kind,
    }))
}

fn parse_hid_boot_mouse(desc: &[u8]) -> Option<MouseEndpointInfo> {
    let mut off = 0usize;
    let mut config_val = 1u8;
    let mut in_hid_pointer = false;
    let mut is_boot_mouse = false;
    let mut iface_num = 0u8;
    let mut report_desc_len = 0u16;
    let mut fallback: Option<MouseEndpointInfo> = None;

    while off + 2 <= desc.len() {
        let len = desc[off] as usize;
        if len < 2 || off + len > desc.len() {
            break;
        }
        let dtype = desc[off + 1];
        if dtype == 2 && len >= 6 {
            config_val = desc[off + 5];
        } else if dtype == 4 && len >= 9 {
            // HID class=3; skip Boot Keyboard (subclass=1, protocol=1).
            let is_hid = desc[off + 5] == 3;
            let subclass = desc[off + 6];
            let protocol = desc[off + 7];
            let is_boot_kbd = is_hid && subclass == 1 && protocol == 1;
            in_hid_pointer = is_hid && !is_boot_kbd;
            is_boot_mouse = is_hid && subclass == 1 && protocol == 2;
            iface_num = desc[off + 2];
            report_desc_len = 0;
        } else if dtype == 0x21 && len >= 9 && in_hid_pointer {
            // HID class descriptor: wDescriptorLength follows bDescriptorType=0x22.
            if desc[off + 6] == 0x22 {
                report_desc_len = u16::from_le_bytes([desc[off + 7], desc[off + 8]]);
            }
        } else if dtype == 5 && len >= 7 && in_hid_pointer {
            let ep_addr = desc[off + 2];
            let bm_attr = desc[off + 3];
            if (ep_addr & 0x80) != 0 && (bm_attr & 0x03) == 3 {
                let mps = u16::from_le_bytes([desc[off + 4], desc[off + 5]]) & 0x7FF;
                let interval = desc[off + 6];
                let info = MouseEndpointInfo {
                    config_value: config_val,
                    iface_num,
                    ep_addr,
                    ep_mps: mps,
                    ep_interval: interval,
                    is_boot_mouse,
                    report_desc_len,
                };
                if is_boot_mouse || report_desc_len > 0 {
                    return Some(info);
                }
                if fallback.is_none() {
                    fallback = Some(info);
                }
            }
        }
        off += len;
    }
    fallback
}

fn compute_xhci_interval(speed: u8, b_interval: u8) -> u8 {
    if speed >= 3 {
        return b_interval.clamp(1, 16) - 1;
    }
    // Low/Full speed: bInterval is in ms; xHCI expects log2(125us frames) in 3..=10.
    let ms = (b_interval as u32).max(1);
    let frames = ms.saturating_mul(8);
    let mut exp = 3u8;
    while (1u32 << exp) < frames && exp < 10 {
        exp += 1;
    }
    exp
}

fn allocate_rings(interrupter: usize) -> Result<XhciRings, XhciError> {
    let event_page = alloc_dma_page()?;
    Ok(XhciRings {
        dcbaa: alloc_dma_page()?,
        cmd: RingProducer::new(alloc_dma_page()?),
        events: EventConsumer {
            page: event_page,
            interrupter,
            index: 0,
            cycle: 1,
        },
        erst: alloc_dma_page()?,
    })
}

fn initialize_rings(rings: &XhciRings) {
    zero_page(rings.dcbaa);
    zero_page(rings.events.page);
    zero_page(rings.erst);

    write64(rings.erst.virt, 0, rings.events.page.phys);
    write32(rings.erst.virt, 8, EVENT_RING_TRBS as u32);
    write32(rings.erst.virt, 12, 0);
}

fn alloc_dma_page() -> Result<DmaPage, XhciError> {
    let pmm = get_pmm().ok_or(XhciError::DmaAlloc)?;
    let PhysicalAddress(phys) = pmm.alloc_frame().ok_or(XhciError::DmaAlloc)?;
    let virt = vmm::phys_to_virt(phys);
    let page = DmaPage {
        phys: phys as u64,
        virt,
    };
    zero_page(page);
    Ok(page)
}

fn zero_page(page: DmaPage) {
    unsafe {
        core::ptr::write_bytes(page.virt as *mut u8, 0, PAGE_SIZE);
    }
}

fn write_command_trb(page: DmaPage, index: usize, trb: Trb) {
    let ptr = (page.virt + index * TRB_SIZE) as *mut Trb;
    unsafe {
        core::ptr::write_volatile(ptr, trb);
    }
}

fn read_event_trb(page: DmaPage, index: usize) -> Trb {
    let ptr = (page.virt + index * TRB_SIZE) as *const Trb;
    unsafe { core::ptr::read_volatile(ptr) }
}

fn trb_type(trb_type: u32) -> u32 {
    trb_type << 10
}

fn ring_doorbell(doorbells: usize, target: usize, value: u32) {
    write32(doorbells, target * 4, value);
}

fn wait_until<F: Fn() -> bool>(condition: F, timeout_error: XhciError) -> Result<(), XhciError> {
    let mut spins = 0usize;
    while spins < TIMEOUT_SPINS {
        if condition() {
            return Ok(());
        }
        unsafe {
            core::arch::asm!("pause", options(nomem, nostack, preserves_flags));
        }
        spins += 1;
    }
    Err(timeout_error)
}

fn read8(base: usize, offset: usize) -> u8 {
    unsafe { core::ptr::read_volatile((base + offset) as *const u8) }
}

fn read16(base: usize, offset: usize) -> u16 {
    unsafe { core::ptr::read_volatile((base + offset) as *const u16) }
}

fn read32(base: usize, offset: usize) -> u32 {
    unsafe { core::ptr::read_volatile((base + offset) as *const u32) }
}

fn write32(base: usize, offset: usize, value: u32) {
    unsafe {
        core::ptr::write_volatile((base + offset) as *mut u32, value);
    }
}

fn write64(base: usize, offset: usize, value: u64) {
    unsafe {
        core::ptr::write_volatile((base + offset) as *mut u64, value);
    }
}

fn write_pci_addr(dev: PciDevice) {
    write_hex(dev.bus as u64, 2);
    serial_write(":");
    write_hex(dev.device as u64, 2);
    serial_write(".");
    write_hex(dev.function as u64, 1);
}

#[inline]
fn write_dec(value: usize) {
    crate::serial::write_dec(value as u64);
}

#[derive(Clone, Copy)]
pub enum XhciError {
    NoMmioBar,
    MmioMap,
    BadCapabilityLength,
    UnsupportedVersion,
    DmaAlloc,
    HaltTimeout,
    ResetTimeout,
    NotReadyTimeout,
    RunTimeout,
    CommandTimeout,
    CommandFailed,
}

impl XhciError {
    pub fn as_str(self) -> &'static str {
        match self {
            XhciError::NoMmioBar => "missing MMIO BAR",
            XhciError::MmioMap => "MMIO map failed",
            XhciError::BadCapabilityLength => "bad capability length",
            XhciError::UnsupportedVersion => "unsupported xHCI version",
            XhciError::DmaAlloc => "DMA allocation failed",
            XhciError::HaltTimeout => "halt timeout",
            XhciError::ResetTimeout => "reset timeout",
            XhciError::NotReadyTimeout => "controller not ready timeout",
            XhciError::RunTimeout => "run timeout",
            XhciError::CommandTimeout => "command timeout",
            XhciError::CommandFailed => "command failed",
        }
    }

    fn code(self) -> usize {
        match self {
            XhciError::NoMmioBar => 1,
            XhciError::MmioMap => 2,
            XhciError::BadCapabilityLength => 3,
            XhciError::UnsupportedVersion => 4,
            XhciError::HaltTimeout => 5,
            XhciError::ResetTimeout => 6,
            XhciError::NotReadyTimeout => 7,
            XhciError::DmaAlloc => 8,
            XhciError::RunTimeout => 9,
            XhciError::CommandTimeout => 10,
            XhciError::CommandFailed => 11,
        }
    }

    fn from_code(code: usize) -> Option<Self> {
        match code {
            1 => Some(XhciError::NoMmioBar),
            2 => Some(XhciError::MmioMap),
            3 => Some(XhciError::BadCapabilityLength),
            4 => Some(XhciError::UnsupportedVersion),
            5 => Some(XhciError::HaltTimeout),
            6 => Some(XhciError::ResetTimeout),
            7 => Some(XhciError::NotReadyTimeout),
            8 => Some(XhciError::DmaAlloc),
            9 => Some(XhciError::RunTimeout),
            10 => Some(XhciError::CommandTimeout),
            11 => Some(XhciError::CommandFailed),
            _ => None,
        }
    }
}
