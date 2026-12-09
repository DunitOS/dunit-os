//! HID-over-I2C input on firmware-described DesignWare controllers.

mod acpi_hid;
mod designware;
mod hid_desc;

use crate::drivers::registry::{self, DeviceClass};
use crate::drivers::usb::hid_mouse::{self, HidPointerLayout};
use crate::serial::{write_dec, write_hex16, write_hex8};
use crate::serial_write;
use crate::sync::SpinLock;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use acpi_hid::{AmdController, AmlI2cDiscovery, ControllerBinding};
use designware::DesignWareController;
use hid_desc::{
    I2cHidDescriptor, PtpPointerEvent, PtpTouchpadLayout, PtpTracker, MAX_INPUT_REPORT_BYTES,
};

const POLL_INTERVAL_NS: u64 = 10_000_000;
const ERROR_BACKOFF_NS: u64 = 50_000_000;

static HAS_TOUCHPAD: AtomicBool = AtomicBool::new(false);

struct I2cHidDevice {
    controller_idx: usize,
    slave_addr: u16,
    speed_hz: u32,
    desc_reg: u16,
    device_id: String,
    desc: I2cHidDescriptor,
    mouse_layout: Option<HidPointerLayout>,
    ptp_layout: Option<PtpTouchpadLayout>,
    tracker: PtpTracker,
    packets: u64,
    ptp_packets: u64,
    mouse_packets: u64,
    errors: u64,
    retry_at: u64,
    buttons: u8,
}

impl I2cHidDevice {
    fn push_touchpad_event(&mut self, event: PtpPointerEvent) {
        if event.dx == 0 && event.dy == 0 && event.wheel == 0 && event.buttons == self.buttons {
            return;
        }
        self.buttons = event.buttons;
        crate::input::push_mouse_relative(event.dx, event.dy, event.buttons, event.wheel);
    }
}

struct I2cState {
    controllers: Vec<DesignWareController>,
    discovery: AmlI2cDiscovery,
    devices: Vec<I2cHidDevice>,
    probe_notes: Vec<String>,
    next_device: usize,
    next_poll_tick: u64,
}

static STATE: SpinLock<I2cState> = SpinLock::new(I2cState {
    controllers: Vec::new(),
    discovery: AmlI2cDiscovery {
        hid_candidates: Vec::new(),
    },
    devices: Vec::new(),
    probe_notes: Vec::new(),
    next_device: 0,
    next_poll_tick: 0,
});

fn delay_us_approx(us: u64) {
    // Coarse CPU pause loop used only during one-shot init.
    let iters = us.saturating_mul(250);
    for _ in 0..iters {
        core::hint::spin_loop();
    }
}

fn try_probe_device(
    ctrl: &mut DesignWareController,
    slave_addr: u16,
    desc_reg: u16,
    speed_hz: u32,
    device_id: &str,
) -> Result<I2cHidDevice, &'static str> {
    ctrl.set_speed(speed_hz)
        .map_err(|_| "cannot set the declared bus speed")?;
    let mut raw_desc = [0u8; 30];
    let reg_bytes = desc_reg.to_le_bytes();
    ctrl.write_read(slave_addr, &reg_bytes, &mut raw_desc)
        .map_err(|_| "HID descriptor read failed")?;
    let desc = I2cHidDescriptor::parse(&raw_desc).ok_or("invalid HID descriptor")?;

    ctrl.write(slave_addr, &desc.set_power_cmd(true))
        .map_err(|_| "SET_POWER failed")?;
    let layouts = (|| {
        delay_us_approx(5_000);
        ctrl.write(slave_addr, &desc.reset_cmd())
            .map_err(|_| "RESET command failed")?;
        let max_input_len = usize::from(desc.max_input_len);
        let mut input = [0u8; MAX_INPUT_REPORT_BYTES];
        let reset_completed = (0..10).any(|_| {
            delay_us_approx(5_000);
            matches!(
                ctrl.read_hid_report(slave_addr, &mut input[..max_input_len]),
                Ok(Some(0))
            )
        });
        if !reset_completed {
            return Err("missing RESET completion report");
        }

        let report_len = usize::from(desc.report_desc_len);
        let mut report_desc = Vec::new();
        report_desc
            .try_reserve_exact(report_len)
            .map_err(|_| "cannot allocate HID report descriptor")?;
        report_desc.resize(report_len, 0);
        ctrl.write_read(
            slave_addr,
            &desc.report_desc_reg.to_le_bytes(),
            &mut report_desc,
        )
        .map_err(|_| "HID report descriptor read failed")?;

        let payload_len = max_input_len - 2;
        let ptp = hid_desc::parse_ptp_touchpad_report(&report_desc)
            .filter(|layout| layout.total_bytes <= payload_len);
        let mouse = hid_mouse::parse_hid_mouse_report(&report_desc).filter(|layout| {
            layout.packet_len() <= payload_len
                && ptp
                    .as_ref()
                    .is_none_or(|ptp| ptp.report_id != layout.report_id)
        });
        if ptp.is_none() && mouse.is_none() {
            return Err("no supported pointer report");
        }
        Ok((ptp, mouse))
    })();
    if layouts.is_err() {
        let _ = ctrl.write(slave_addr, &desc.set_power_cmd(false));
    }
    let (ptp_layout, mouse_layout) = layouts?;

    let mode = if ptp_layout.is_some() {
        if mouse_layout.is_some() {
            "ptp+mouse"
        } else {
            "ptp"
        }
    } else {
        "mouse"
    };

    serial_write("[I2C-HID] initialized ctrl=");
    write_dec(ctrl.index as u64);
    serial_write(" addr=0x");
    write_hex8(slave_addr as u8);
    serial_write(" desc_reg=0x");
    write_hex16(desc_reg);
    serial_write(" vid:pid=");
    write_hex16(desc.vendor_id);
    serial_write(":");
    write_hex16(desc.product_id);
    serial_write(" mode=");
    serial_write(mode);
    serial_write("\r\n");

    Ok(I2cHidDevice {
        controller_idx: ctrl.index,
        slave_addr,
        speed_hz,
        desc_reg,
        device_id: String::from(device_id),
        desc,
        mouse_layout,
        ptp_layout,
        tracker: PtpTracker::new(),
        packets: 0,
        ptp_packets: 0,
        mouse_packets: 0,
        errors: 0,
        retry_at: 0,
        buttons: 0,
    })
}

pub fn init() {
    let Some(aml) = crate::acpi::aml_tables() else {
        STATE
            .lock()
            .probe_notes
            .push(String::from("ACPI AML namespace unavailable or incomplete"));
        serial_write("[I2C-HID] active=0\r\n");
        return;
    };
    let discovery = acpi_hid::scan_aml_tables(&aml);
    drop(aml);
    let mut notes = Vec::new();
    let mut bindings = Vec::new();
    for candidate in &discovery.hid_candidates {
        let (Some(binding), Some(register)) = (candidate.controller, candidate.hid_desc_reg) else {
            notes.push(format!(
                "{}: no static controller and HID register binding",
                candidate.device_id
            ));
            continue;
        };
        if discovery.hid_candidates.iter().any(|other| {
            !core::ptr::eq(candidate, other)
                && other.slave_addr == candidate.slave_addr
                && other.controller == Some(binding)
        }) {
            notes.push(format!(
                "{}: conflicting device claims for I2C address 0x{:02x}",
                candidate.device_id, candidate.slave_addr
            ));
            continue;
        }
        bindings.push((candidate, binding, register));
    }
    let allowed: Vec<_> = bindings.iter().map(|(_, binding, _)| *binding).collect();
    let mut controllers = designware::discover_controllers(&allowed);

    serial_write("[I2C] DesignWare controllers=");
    write_dec(controllers.len() as u64);
    serial_write(" acpi_hid_cands=");
    write_dec(discovery.hid_candidates.len() as u64);
    serial_write("\r\n");

    let mut devices = Vec::new();
    for (cand, binding, register) in bindings {
        let Some(ctrl) = controllers.iter_mut().find(|ctrl| ctrl.binding == binding) else {
            notes.push(format!("{}: bound controller unavailable", cand.device_id));
            continue;
        };
        match try_probe_device(
            ctrl,
            cand.slave_addr,
            register,
            cand.speed_hz,
            &cand.device_id,
        ) {
            Ok(dev) => devices.push(dev),
            Err(reason) => notes.push(format!("{}: {}", cand.device_id, reason)),
        }
    }

    let active = !devices.is_empty();
    if active {
        registry::register("i2c-hid0", DeviceClass::Input, "i2c-hid-touchpad");
    }

    let mut state = STATE.lock();
    state.controllers = controllers;
    state.discovery = discovery;
    state.devices = devices;
    state.probe_notes = notes;
    HAS_TOUCHPAD.store(active, Ordering::Release);
    serial_write("[I2C-HID] active=");
    write_dec(state.devices.len() as u64);
    serial_write("\r\n");
}

fn dispatch_report(dev: &mut I2cHidDevice, payload: &[u8], now_ticks: u64) {
    if payload.is_empty() {
        return;
    }
    if let Some(ptp) = &dev.ptp_layout {
        let id_ok = ptp
            .report_id
            .map_or(true, |id| payload.first().copied() == Some(id));
        if id_ok {
            if let Some(ev) = dev.tracker.process_packet(ptp, payload, now_ticks) {
                dev.ptp_packets = dev.ptp_packets.saturating_add(1);
                dev.push_touchpad_event(ev);
            }
            return;
        }
    }

    if let Some(mouse) = &dev.mouse_layout {
        if let Some((dx, dy, buttons, wheel)) = mouse.decode_complete_relative_packet(payload) {
            dev.mouse_packets = dev.mouse_packets.saturating_add(1);
            dev.push_touchpad_event(PtpPointerEvent {
                dx,
                dy,
                buttons,
                wheel,
            });
        }
    }
}

pub fn is_active() -> bool {
    HAS_TOUCHPAD.load(Ordering::Acquire)
}

pub fn poll() {
    if !is_active() {
        return;
    }
    let Some(mut state) = STATE.try_lock() else {
        return;
    };

    let now = crate::clock::monotonic_ns();
    let tick = now / POLL_INTERVAL_NS;
    if tick < state.next_poll_tick {
        return;
    }
    state.next_poll_tick = tick.saturating_add(1);
    let index = state.next_device;
    state.next_device = (index + 1) % state.devices.len();
    let I2cState {
        controllers,
        devices,
        ..
    } = &mut *state;

    let dev = &mut devices[index];
    if let Some(ev) = dev.tracker.release_tap_if_pending() {
        dev.push_touchpad_event(ev);
    }
    if now < dev.retry_at {
        return;
    }

    let Some(ctrl) = controllers.get_mut(dev.controller_idx) else {
        return;
    };

    let mut buf = [0u8; MAX_INPUT_REPORT_BYTES];
    let max_len = usize::from(dev.desc.max_input_len);
    let result = ctrl
        .set_speed(dev.speed_hz)
        .and_then(|()| ctrl.read_hid_report(dev.slave_addr, &mut buf[..max_len]));
    let completed_at = crate::clock::monotonic_ns();
    match result {
        Ok(Some(len)) if len > 2 => {
            dev.packets = dev.packets.saturating_add(1);
            dispatch_report(dev, &buf[2..len], completed_at / POLL_INTERVAL_NS);
        }
        Ok(_) => {}
        Err(_) => {
            dev.errors = dev.errors.saturating_add(1);
            dev.retry_at = completed_at.saturating_add(ERROR_BACKOFF_NS);
        }
    }
}

pub fn dump_status(out: &mut String) {
    let state = STATE.lock();
    out.push_str(&format!(
        "DesignWare I2C controllers: {} (ACPI HID candidates: {})\n",
        state.controllers.len(),
        state.discovery.hid_candidates.len()
    ));

    for c in &state.controllers {
        let loc = match c.binding {
            ControllerBinding::Pci((b, d, f)) => format!("PCI {:02x}:{:02x}.{:x}", b, d, f),
            ControllerBinding::AmdMmio {
                kind: AmdController::Amd0010,
                ..
            } => String::from("ACPI AMD0010"),
            ControllerBinding::AmdMmio {
                kind: AmdController::Amdi0010,
                ..
            } => String::from("ACPI AMDI0010"),
        };
        out.push_str(&format!("  i2c{}: {}", c.index, loc));
        if let Some((vendor, device)) = c.pci_id {
            out.push_str(&format!(" {:04x}:{:04x}", vendor, device));
        }
        out.push_str(&format!(
            " mmio=0x{:x} fifo={}/{}\n",
            c.phys_base, c.tx_fifo_depth, c.rx_fifo_depth
        ));
    }

    for cand in &state.discovery.hid_candidates {
        out.push_str(&format!(
            "  acpi {}: addr=0x{:02x} speed={}Hz desc_reg={:?} src={}\n",
            cand.device_id, cand.slave_addr, cand.speed_hz, cand.hid_desc_reg, cand.resource_source
        ));
    }

    for note in &state.probe_notes {
        out.push_str(&format!("  note: {}\n", note));
    }

    if state.devices.is_empty() {
        out.push_str("Active I2C-HID touchpads: none\n");
    } else {
        for (i, d) in state.devices.iter().enumerate() {
            let ptp_info = match &d.ptp_layout {
                Some(p) => format!("id={:?} slots={}", p.report_id, p.slots.len()),
                None => String::from("none"),
            };
            let mouse_info = match &d.mouse_layout {
                Some(m) => format!("id={:?}", m.report_id),
                None => String::from("none"),
            };
            out.push_str(&format!(
                "  tp{}: i2c{} addr=0x{:02x} reg=0x{:04x} vid:pid={:04x}:{:04x} src=acpi({})\n",
                i,
                d.controller_idx,
                d.slave_addr,
                d.desc_reg,
                d.desc.vendor_id,
                d.desc.product_id,
                d.device_id
            ));
            out.push_str(&format!(
                "       ptp=[{}] mouse=[{}] pkts={} (ptp={} mouse={}) errs={}\n",
                ptp_info, mouse_info, d.packets, d.ptp_packets, d.mouse_packets, d.errors
            ));
        }
    }
}

pub fn poll_snapshot() -> (u64, u64) {
    let state = STATE.lock();
    let pkts: u64 = state.devices.iter().map(|d| d.packets).sum();
    let errs: u64 = state.devices.iter().map(|d| d.errors).sum();
    (pkts, errs)
}
