//! Poll HID endpoints on directly connected devices found at startup. One USB
//! boot keyboard can coexist with pointers on separate ports or on different
//! HID interfaces of one device. Hub traversal, alternate interfaces, and
//! hotplug enumeration are unsupported.

mod hid_descriptor;
mod hid_device;

use self::hid_device::configure_hid_on_port;
use super::hid_keyboard::BootKeyboard;
use crate::drivers::pci::{self, PciBar, PciDevice};
use crate::memory::pmm::{get_pmm, PhysicalAddress};
use crate::memory::vmm;
use crate::serial::write_hex;
use crate::serial_write;
use crate::sync::SpinLock;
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
const MAX_HID_POINTERS: usize = 4;
const MAX_HID_ENDPOINTS: usize = MAX_HID_POINTERS + 1;
const MAX_HID_REPORT_BYTES: usize = 64;
const TIMEOUT_SPINS: usize = 25_000_000;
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
const TRB_TYPE_RESET_ENDPOINT_COMMAND: u32 = 14;
const TRB_TYPE_SET_TR_DEQUEUE_POINTER_COMMAND: u32 = 16;
const TRB_TYPE_TRANSFER_EVENT: u32 = 32;
const TRB_TYPE_COMMAND_COMPLETION_EVENT: u32 = 33;
const TRB_TYPE_PORT_STATUS_CHANGE_EVENT: u32 = 34;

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
static XHCI_COMMAND_ERROR: AtomicUsize = AtomicUsize::new(0);
static XHCI_SCRATCHPADS: AtomicUsize = AtomicUsize::new(0);
static XHCI_BOUND_MICE: AtomicUsize = AtomicUsize::new(0);
static XHCI_BOUND_KEYBOARDS: AtomicUsize = AtomicUsize::new(0);
static XHCI_EVENTS_SEEN: AtomicUsize = AtomicUsize::new(0);
static XHCI_MOUSE_PACKETS: AtomicUsize = AtomicUsize::new(0);
static XHCI_POLL_CALLS: AtomicUsize = AtomicUsize::new(0);
static XHCI_LAST_TRB_CODE: AtomicUsize = AtomicUsize::new(0);
static XHCI_LAST_MOUSE_LEN: AtomicUsize = AtomicUsize::new(0);
static XHCI_LAST_MOUSE_PKT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

const DIAG_CAP: usize = 4096;

struct DiagLog {
    buf: [u8; DIAG_CAP],
    len: usize,
}

impl DiagLog {
    const fn new() -> Self {
        Self {
            buf: [0; DIAG_CAP],
            len: 0,
        }
    }

    fn clear(&mut self) {
        self.len = 0;
    }

    fn push_str(&mut self, s: &str) {
        let bytes = s.as_bytes();
        let avail = DIAG_CAP.saturating_sub(self.len);
        let take = bytes.len().min(avail);
        if take > 0 {
            self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
            self.len += take;
        }
    }

    fn push_dec(&mut self, mut val: usize) {
        let mut tmp = [0u8; 20];
        let mut i = tmp.len();
        if val == 0 {
            self.push_str("0");
            return;
        }
        while val > 0 {
            i -= 1;
            tmp[i] = b'0' + (val % 10) as u8;
            val /= 10;
        }
        if let Ok(s) = core::str::from_utf8(&tmp[i..]) {
            self.push_str(s);
        }
    }

    fn push_hex(&mut self, val: u64, digits: usize) {
        let mut tmp = [0u8; 16];
        let n = digits.clamp(1, 16);
        for idx in 0..n {
            let nibble = ((val >> ((n - 1 - idx) * 4)) & 0xF) as u8;
            tmp[idx] = if nibble < 10 {
                b'0' + nibble
            } else {
                b'a' + (nibble - 10)
            };
        }
        if let Ok(s) = core::str::from_utf8(&tmp[..n]) {
            self.push_str(s);
        }
    }
}

static DIAG_LOG: SpinLock<DiagLog> = SpinLock::new(DiagLog::new());

pub(super) fn diag_str(s: &str) {
    DIAG_LOG.lock().push_str(s);
}

pub(super) fn diag_dec(val: usize) {
    DIAG_LOG.lock().push_dec(val);
}

pub(super) fn diag_hex(val: u64, digits: usize) {
    DIAG_LOG.lock().push_hex(val, digits);
}

pub fn copy_diagnostics(out: &mut [u8]) -> usize {
    let guard = DIAG_LOG.lock();
    let count = guard.len.min(out.len());
    out[..count].copy_from_slice(&guard.buf[..count]);
    count
}

#[derive(Clone, Copy)]
pub struct XhciStatus {
    pub found: usize,
    pub initialized: usize,
    pub connected_ports: usize,
    pub scratchpad_buffers: usize,
    pub bound_mice: usize,
    pub bound_keyboards: usize,
    pub poll_calls: usize,
    pub events_seen: usize,
    pub mouse_packets: usize,
    pub last_trb_code: usize,
    pub last_mouse_len: usize,
    pub last_mouse_pkt: u64,
    pub last_error: Option<XhciError>,
    pub command_error: Option<XhciError>,
}

#[derive(Clone, Copy)]
struct XhciController {
    pci: PciDevice,
    mmio_phys: u64,
    mmio_virt: usize,
    cap_length: usize,
    max_slots: u8,
    max_ports: u8,
    scratchpad_buffers: usize,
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

    fn current_dequeue_phys(&self) -> u64 {
        self.page.phys + (self.index * TRB_SIZE) as u64
    }

    fn enqueue(&mut self, parameter: u64, status: u32, control_flags: u32) -> u64 {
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
        let trb_phys = self.page.phys + (self.index * TRB_SIZE) as u64;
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
        trb_phys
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

    fn wait_control(
        &mut self,
        slot: u8,
        data_trb: Option<u64>,
        status_trb: u64,
        requested: usize,
    ) -> Result<Option<usize>, XhciError> {
        let mut received = requested;
        let mut spins = 0usize;
        while spins < TIMEOUT_SPINS {
            if let Some(ev) = self.pop() {
                let ev_type = (ev.control >> 10) & 0x3F;
                let ev_slot = ((ev.control >> 24) & 0xFF) as u8;
                let ev_ep = ((ev.control >> 16) & 0x1F) as u8;
                if ev_type == TRB_TYPE_TRANSFER_EVENT && ev_slot == slot && ev_ep == 1 {
                    let code = ((ev.status >> 24) & 0xFF) as u8;
                    let residual = (ev.status & 0x00FF_FFFF) as usize;
                    if Some(ev.parameter) == data_trb {
                        let Some(length) = transfer_length(code, requested, residual) else {
                            return Ok(None);
                        };
                        received = length;
                        // A short data stage still has a control status stage.
                    } else if ev.parameter == status_trb {
                        return Ok(transfer_length(code, 0, residual).map(|_| received));
                    } else if code != 1 && code != 13 {
                        // A setup-stage error terminates the TD before the status stage.
                        return Ok(None);
                    }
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

fn recover_halted_ep0(doorbells: usize, rings: &mut XhciRings, slot_id: u8, ep0: &RingProducer) {
    let slot = u32::from(slot_id) << 24;
    let dci1 = 1u32 << 16;
    let _ = send_command(
        doorbells,
        rings,
        0,
        0,
        trb_type(TRB_TYPE_RESET_ENDPOINT_COMMAND) | slot | dci1,
    );
    let deq = ep0.current_dequeue_phys() | u64::from(ep0.cycle);
    let _ = send_command(
        doorbells,
        rings,
        deq,
        0,
        trb_type(TRB_TYPE_SET_TR_DEQUEUE_POINTER_COMMAND) | slot | dci1,
    );
}

enum HidKind {
    BootMouse,
    Report(super::hid_mouse::HidPointerLayout),
    Keyboard(BootKeyboard),
}

impl HidKind {
    fn pointer_absolute(&self) -> Option<bool> {
        match self {
            Self::BootMouse => Some(false),
            Self::Report(layout) => Some(layout.is_absolute()),
            Self::Keyboard(_) => None,
        }
    }
}

struct HidEndpoint {
    port_num: u8,
    slot_id: u8,
    dci: u8,
    report_bytes: usize,
    ring: RingProducer,
    buf: DmaPage,
    kind: HidKind,
}

impl HidEndpoint {
    fn retire_keyboard(&mut self) {
        if let HidKind::Keyboard(keyboard) = &mut self.kind {
            keyboard.release_all();
            // Keep DMA backing allocated for the controller's lifetime.
            self.port_num = 0;
        }
    }

    fn submit(&mut self, doorbells: usize) {
        self.ring.enqueue(
            self.buf.phys,
            self.report_bytes as u32,
            trb_type(TRB_TYPE_NORMAL) | TRB_IOC | TRB_ISP,
        );
        core::sync::atomic::fence(Ordering::Release);
        ring_doorbell(doorbells, self.slot_id as usize, self.dci as u32);
    }

    fn complete(&mut self, doorbells: usize, code: u8, residual: usize) {
        XHCI_LAST_TRB_CODE.store(code as usize, Ordering::Relaxed);
        if let Some(received) = transfer_length(code, self.report_bytes, residual) {
            let mut packet = [0; MAX_HID_REPORT_BYTES];
            unsafe {
                core::ptr::copy_nonoverlapping(
                    self.buf.virt as *const u8,
                    packet.as_mut_ptr(),
                    received,
                );
            }
            let packet = &packet[..received];
            match &mut self.kind {
                HidKind::Keyboard(keyboard) => keyboard.handle_report(packet),
                HidKind::BootMouse => {
                    XHCI_MOUSE_PACKETS.fetch_add(1, Ordering::Relaxed);
                    record_mouse_pkt(packet);
                    super::hid_mouse::handle_boot_mouse_packet(packet);
                }
                HidKind::Report(layout) if packet.len() >= 3 => {
                    XHCI_MOUSE_PACKETS.fetch_add(1, Ordering::Relaxed);
                    record_mouse_pkt(packet);
                    super::hid_mouse::handle_hid_pointer_packet(layout, packet);
                }
                HidKind::Report(_) => {}
            }
        }
        let keyboard_stopped =
            matches!(self.kind, HidKind::Keyboard(_)) && matches!(code, 3..=6 | 26..=28);
        if keyboard_stopped {
            self.retire_keyboard();
        } else if code != 26 {
            self.submit(doorbells);
        }
    }
}

fn transfer_length(code: u8, requested: usize, residual: usize) -> Option<usize> {
    if code == 1 || code == 13 {
        requested.checked_sub(residual)
    } else {
        None
    }
}

struct XhciActive {
    ports_base: usize,
    doorbells: usize,
    events: EventConsumer,
    endpoints: [Option<HidEndpoint>; MAX_HID_ENDPOINTS],
}

struct XhciActiveList {
    controllers: [Option<XhciActive>; MAX_CONTROLLERS],
    count: usize,
}

static ACTIVE_XHCI: SpinLock<XhciActiveList> = SpinLock::new(XhciActiveList {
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

pub fn init() {
    let mut found = 0usize;
    let mut initialized = 0usize;
    let mut connected_ports = 0usize;
    let mut total_mice = 0usize;
    let mut total_keyboards = 0usize;
    let mut total_scratchpads = 0usize;
    let mut pointer_absolute: Option<bool> = None;
    let mut keyboard_bound = false;
    XHCI_LAST_ERROR.store(0, Ordering::Relaxed);
    XHCI_COMMAND_ERROR.store(0, Ordering::Relaxed);
    XHCI_SCRATCHPADS.store(0, Ordering::Relaxed);
    XHCI_BOUND_MICE.store(0, Ordering::Relaxed);
    XHCI_BOUND_KEYBOARDS.store(0, Ordering::Relaxed);
    XHCI_EVENTS_SEEN.store(0, Ordering::Relaxed);
    XHCI_MOUSE_PACKETS.store(0, Ordering::Relaxed);
    XHCI_POLL_CALLS.store(0, Ordering::Relaxed);
    XHCI_LAST_TRB_CODE.store(0, Ordering::Relaxed);
    XHCI_LAST_MOUSE_LEN.store(0, Ordering::Relaxed);
    XHCI_LAST_MOUSE_PKT.store(0, Ordering::Relaxed);
    DIAG_LOG.lock().clear();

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

        diag_str("ctrl ");
        diag_hex(dev.bus as u64, 2);
        diag_str(":");
        diag_hex(dev.device as u64, 2);
        diag_str(".");
        diag_hex(dev.function as u64, 1);
        diag_str(" ");
        diag_hex(dev.vendor_id as u64, 4);
        diag_str(":");
        diag_hex(dev.device_id as u64, 4);

        match bring_up_controller(dev) {
            Ok(controller) => {
                initialized += 1;
                total_scratchpads += controller.scratchpad_buffers;
                diag_str(" OK ports=");
                diag_dec(controller.max_ports as usize);
                diag_str(" sp=");
                diag_dec(controller.scratchpad_buffers);
                diag_str(" csz=");
                diag_dec(controller.context_size);
                diag_str("\n");
                log_controller(controller);
                connected_ports += log_ports(controller);
                match setup_and_enumerate(controller, !keyboard_bound) {
                    Ok(Some(mut active)) => {
                        let mut pointers = 0;
                        let mut keyboards = 0;
                        for endpoint in active.endpoints.iter_mut().flatten() {
                            if let Some(absolute) = endpoint.kind.pointer_absolute() {
                                pointers += 1;
                                pointer_absolute =
                                    Some(absolute || pointer_absolute.unwrap_or(false));
                            } else {
                                keyboards += 1;
                            }
                        }
                        let mut guard = ACTIVE_XHCI.lock();
                        if guard.count < MAX_CONTROLLERS {
                            let idx = guard.count;
                            for endpoint in active.endpoints.iter_mut().flatten() {
                                endpoint.submit(active.doorbells);
                            }
                            guard.controllers[idx] = Some(active);
                            guard.count += 1;
                            keyboard_bound |= keyboards != 0;
                            total_mice += pointers;
                            total_keyboards += keyboards;
                            serial_write("[USB:xHCI] polling active hid_mice=");
                            write_dec(pointers);
                            serial_write(" hid_keyboards=");
                            write_dec(keyboards);
                            serial_write("\r\n");
                        } else {
                            let op = controller.mmio_virt + controller.cap_length;
                            let _ = halt_controller(op);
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
                        XHCI_COMMAND_ERROR.store(error.code(), Ordering::Relaxed);
                        diag_str("  enum ERR ");
                        diag_str(error.as_str());
                        diag_str("\n");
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
                diag_str(" ERR ");
                diag_str(error.as_str());
                diag_str("\n");
                serial_write("[USB:xHCI] init failed: ");
                serial_write(error.as_str());
                serial_write("\r\n");
            }
        }
    });

    if let Some(absolute) = pointer_absolute {
        crate::input::set_mouse_relative_source(!absolute);
    }

    serial_write("[USB:xHCI] controllers found=");
    write_dec(found);
    serial_write(" initialized=");
    write_dec(initialized);
    serial_write("\r\n");

    XHCI_FOUND.store(found, Ordering::Relaxed);
    XHCI_INITIALIZED.store(initialized, Ordering::Relaxed);
    XHCI_CONNECTED_PORTS.store(connected_ports, Ordering::Relaxed);
    XHCI_SCRATCHPADS.store(total_scratchpads, Ordering::Relaxed);
    XHCI_BOUND_MICE.store(total_mice, Ordering::Relaxed);
    XHCI_BOUND_KEYBOARDS.store(total_keyboards, Ordering::Relaxed);
}

pub fn poll() {
    XHCI_POLL_CALLS.fetch_add(1, Ordering::Relaxed);
    let Some(mut guard) = ACTIVE_XHCI.try_lock() else {
        return;
    };
    let count = guard.count;
    for idx in 0..count {
        let Some(ctrl) = guard.controllers[idx].as_mut() else {
            continue;
        };
        let mut drained = 0usize;
        while drained < 128 {
            let Some(ev) = ctrl.events.pop() else {
                break;
            };
            drained += 1;
            XHCI_EVENTS_SEEN.fetch_add(1, Ordering::Relaxed);
            let ev_type = (ev.control >> 10) & 0x3F;
            if ev_type == TRB_TYPE_PORT_STATUS_CHANGE_EVENT {
                let port = (ev.parameter >> 24) as u8;
                if let Some(endpoint) = ctrl.endpoints.iter_mut().flatten().find(|endpoint| {
                    port != 0
                        && endpoint.port_num == port
                        && matches!(endpoint.kind, HidKind::Keyboard(_))
                }) {
                    let portsc = read32(ctrl.ports_base, (port as usize - 1) * OP_PORT_STRIDE);
                    if portsc & PORTSC_CURRENT_CONNECT_STATUS == 0 {
                        endpoint.retire_keyboard();
                    }
                }
            }
            if ev_type != TRB_TYPE_TRANSFER_EVENT {
                continue;
            }
            let code = ((ev.status >> 24) & 0xFF) as u8;
            let slot_id = ((ev.control >> 24) & 0xFF) as u8;
            let dci = ((ev.control >> 16) & 0x1F) as u8;
            let residual = (ev.status & 0x00FF_FFFF) as usize;
            if let Some(endpoint) = ctrl.endpoints.iter_mut().flatten().find(|endpoint| {
                endpoint.port_num != 0 && endpoint.slot_id == slot_id && endpoint.dci == dci
            }) {
                endpoint.complete(ctrl.doorbells, code, residual);
            }
        }
    }
}

pub fn status() -> XhciStatus {
    XhciStatus {
        found: XHCI_FOUND.load(Ordering::Relaxed),
        initialized: XHCI_INITIALIZED.load(Ordering::Relaxed),
        connected_ports: XHCI_CONNECTED_PORTS.load(Ordering::Relaxed),
        scratchpad_buffers: XHCI_SCRATCHPADS.load(Ordering::Relaxed),
        bound_mice: XHCI_BOUND_MICE.load(Ordering::Relaxed),
        bound_keyboards: XHCI_BOUND_KEYBOARDS.load(Ordering::Relaxed),
        poll_calls: XHCI_POLL_CALLS.load(Ordering::Relaxed),
        events_seen: XHCI_EVENTS_SEEN.load(Ordering::Relaxed),
        mouse_packets: XHCI_MOUSE_PACKETS.load(Ordering::Relaxed),
        last_trb_code: XHCI_LAST_TRB_CODE.load(Ordering::Relaxed),
        last_mouse_len: XHCI_LAST_MOUSE_LEN.load(Ordering::Relaxed),
        last_mouse_pkt: XHCI_LAST_MOUSE_PKT.load(Ordering::Relaxed),
        last_error: XhciError::from_code(XHCI_LAST_ERROR.load(Ordering::Relaxed)),
        command_error: XhciError::from_code(XHCI_COMMAND_ERROR.load(Ordering::Relaxed)),
    }
}

fn record_mouse_pkt(packet: &[u8]) {
    let len = packet.len().min(8);
    let mut raw = [0u8; 8];
    raw[..len].copy_from_slice(&packet[..len]);
    XHCI_LAST_MOUSE_PKT.store(u64::from_le_bytes(raw), Ordering::Relaxed);
    XHCI_LAST_MOUSE_LEN.store(packet.len(), Ordering::Relaxed);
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
        let scratchpad_buffers = ((((hcsparams2 >> 21) & 0x1F) << 5)
            | ((hcsparams2 >> 27) & 0x1F)) as usize;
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
        claim_bios_ownership(mmio_virt, hccparams1);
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
            scratchpad_buffers,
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
    let mut powered_on = false;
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
            powered_on = true;
            portsc = read32(op, portsc_offset);
        }

        if (portsc & PORTSC_CURRENT_CONNECT_STATUS) != 0 {
            connected += 1;
            diag_str("  port ");
            diag_dec(port_index + 1);
            diag_str(" spd=");
            diag_dec(((portsc >> 10) & 0xF) as usize);
            diag_str(" sc=");
            diag_hex(portsc as u64, 8);
            diag_str("\n");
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

    if powered_on || connected == 0 {
        spin_pause(4_000_000);
        if connected == 0 {
            for port_index in 0..ports {
                let portsc_offset = OP_PORTS_BASE + port_index * OP_PORT_STRIDE;
                let portsc = read32(op, portsc_offset);
                if (portsc & PORTSC_CURRENT_CONNECT_STATUS) != 0 {
                    connected += 1;
                    diag_str("  port ");
                    diag_dec(port_index + 1);
                    diag_str(" settled spd=");
                    diag_dec(((portsc >> 10) & 0xF) as usize);
                    diag_str(" sc=");
                    diag_hex(portsc as u64, 8);
                    diag_str("\n");
                    serial_write("[USB:xHCI] port ");
                    write_dec(port_index + 1);
                    serial_write(" settled enabled=");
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
            }
        }
    }

    serial_write("[USB:xHCI] connected ports=");
    write_dec(connected);
    serial_write("\r\n");
    connected
}

fn setup_and_enumerate(
    controller: XhciController,
    allow_keyboard: bool,
) -> Result<Option<XhciActive>, XhciError> {
    let op = controller.mmio_virt + controller.cap_length;
    let runtime = controller.mmio_virt + controller.runtime_offset as usize;
    let doorbells = controller.mmio_virt + controller.doorbell_offset as usize;
    let interrupter = runtime + 0x20;

    let mut rings = allocate_rings(interrupter)?;
    initialize_rings(&rings);
    setup_scratchpads(&rings, controller.scratchpad_buffers)?;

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

    let mut endpoints = [const { None }; MAX_HID_ENDPOINTS];
    let mut pointer_count = 0usize;
    let mut keyboard_count = 0usize;
    let ports = (controller.max_ports as usize).min(32);

    for port_idx in 0..ports {
        let portsc_off = OP_PORTS_BASE + port_idx * OP_PORT_STRIDE;
        let portsc = read32(op, portsc_off);
        if (portsc & PORTSC_CURRENT_CONNECT_STATUS) == 0 {
            continue;
        }
        let speed = match reset_port(op, portsc_off) {
            Ok(speed) => speed,
            Err(err) => {
                diag_str("  port ");
                diag_dec(port_idx + 1);
                diag_str(" reset ERR ");
                diag_str(err.as_str());
                diag_str(" sc=");
                diag_hex(read32(op, portsc_off) as u64, 8);
                diag_str("\n");
                continue;
            }
        };
        if pointer_count == MAX_HID_POINTERS && (!allow_keyboard || keyboard_count != 0) {
            break;
        }
        let port_endpoints = match configure_hid_on_port(
            controller,
            doorbells,
            &mut rings,
            port_idx as u8 + 1,
            speed,
            allow_keyboard && keyboard_count == 0,
            pointer_count < MAX_HID_POINTERS,
        ) {
            Ok(endpoints) => endpoints,
            Err(XhciError::CommandTimeout) => return Err(XhciError::CommandTimeout),
            Err(err) => {
                diag_str("  port ");
                diag_dec(port_idx + 1);
                diag_str(" cfg ERR ");
                diag_str(err.as_str());
                diag_str("\n");
                continue;
            }
        };
        for ep in port_endpoints.into_iter().flatten() {
            let index = pointer_count + keyboard_count;
            diag_str("  bound p=");
            diag_dec(port_idx + 1);
            diag_str(" ");
            diag_str(match ep.kind.pointer_absolute() {
                Some(true) => "tablet",
                Some(false) => "mouse",
                None => "kbd",
            });
            diag_str(" slot=");
            diag_dec(ep.slot_id as usize);
            diag_str(" dci=");
            diag_dec(ep.dci as usize);
            diag_str(" bytes=");
            diag_dec(ep.report_bytes);
            diag_str("\n");
            serial_write(match ep.kind.pointer_absolute() {
                Some(true) => "[USB:xHCI] HID tablet bound port=",
                Some(false) => "[USB:xHCI] HID mouse bound port=",
                None => "[USB:xHCI] HID keyboard bound port=",
            });
            write_dec(port_idx + 1);
            serial_write(" slot=");
            write_dec(ep.slot_id as usize);
            serial_write(" dci=");
            write_dec(ep.dci as usize);
            serial_write(" report_bytes=");
            write_dec(ep.report_bytes);
            serial_write("\r\n");
            if ep.kind.pointer_absolute().is_some() {
                pointer_count += 1;
            } else {
                keyboard_count += 1;
            }
            endpoints[index] = Some(ep);
        }
    }

    if pointer_count + keyboard_count == 0 {
        return Ok(None);
    }

    Ok(Some(XhciActive {
        ports_base: op + OP_PORTS_BASE,
        doorbells,
        events: rings.events,
        endpoints,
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
    write32(
        op,
        portsc_off,
        (post & PORTSC_PORT_POWER) | PORTSC_CHANGE_BITS,
    );
    spin_pause(500_000);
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

fn setup_scratchpads(rings: &XhciRings, count: usize) -> Result<(), XhciError> {
    if count == 0 {
        return Ok(());
    }
    let bounded = count.min(PAGE_SIZE / 8);
    let array = alloc_dma_page()?;
    for idx in 0..bounded {
        let buf = alloc_dma_page()?;
        write64(array.virt, idx * 8, buf.phys);
    }
    write64(rings.dcbaa.virt, 0, array.phys);
    Ok(())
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

fn spin_pause(spins: usize) {
    for _ in 0..spins {
        unsafe {
            core::arch::asm!("pause", options(nomem, nostack, preserves_flags));
        }
    }
}

fn claim_bios_ownership(mmio_virt: usize, hccparams1: u32) {
    let mut offset = ((hccparams1 >> 16) as usize) * 4;
    for _ in 0..64 {
        if offset == 0 || offset + 8 > XHCI_MMIO_MAP_SIZE {
            break;
        }
        let cap = read32(mmio_virt, offset);
        if (cap & 0xFF) == 1 {
            if (cap & (1 << 16)) != 0 {
                write32(mmio_virt, offset, cap | (1 << 24));
                let _ = wait_until(
                    || (read32(mmio_virt, offset) & (1 << 16)) == 0,
                    XhciError::HaltTimeout,
                );
                serial_write("[USB:xHCI] BIOS handoff complete\r\n");
            }
            // Clear SMI enables and RW1C status flags in USBLEGCTLSTS.
            write32(mmio_virt, offset + 4, 0xE000_0000);
            break;
        }
        let next = ((cap >> 8) & 0xFF) as usize * 4;
        if next == 0 {
            break;
        }
        offset = offset.saturating_add(next);
    }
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

#[cfg(test)]
#[path = "xhci_tests.rs"]
mod tests;
