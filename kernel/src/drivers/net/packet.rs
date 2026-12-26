//! Hardware-independent ownership of copied Ethernet packet queues.

use super::{e1000, rings, rtl8139, rtl8168, virtio_net, LegacyRoute, MappedRegisters, NicKind, PciDevice};
use crate::sync::{IrqSafeSpinLock, SpinLock};
use crate::syscall::{EAGAIN, EBUSY, EFBIG, EIO, ENOENT, ENOMEM, EOPNOTSUPP, EPIPE};
use dunit_packet_abi::{encode_record, record_len, Records, MAX_BATCH_LEN, MAX_RECORDS};
use core::sync::atomic::{AtomicUsize, Ordering};

pub const MAX_NICS: usize = 4;

pub(crate) const READ: u32 = 1;
pub(crate) const WRITE: u32 = 2;
pub(crate) const HANGUP: u32 = 4;
pub(crate) const ERROR: u32 = 8;

#[derive(Clone, Copy)]
struct Reference {
    device: PciDevice,
    kind: NicKind,
    mac: [u8; 6],
    link_up: bool,
}

static REFERENCES: SpinLock<[Option<Reference>; MAX_NICS]> = SpinLock::new([None; MAX_NICS]);
static SESSIONS: SpinLock<[Owner; MAX_NICS]> = SpinLock::new([
    Owner::idle(),
    Owner::idle(),
    Owner::idle(),
    Owner::idle(),
]);
static ACTIVE_SESSIONS: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StartError {
    NoMemory,
    Device,
    Quarantined,
}

pub(super) trait Hardware {
    fn mac(&self) -> [u8; 6];
    fn link_up(&mut self) -> bool;
    fn failed(&self) -> bool;
    fn counters(&self) -> &rings::Counters;
    fn rx_drops(&self) -> u64;
    fn tx_errors(&self) -> u64;
    fn tx_ready(&self) -> bool;
    fn rx_frame(&self, index: usize) -> Option<&[u8]>;
    fn consume_rx(&mut self, count: usize);
    fn submit_packet(&mut self, frame: &[u8]) -> Result<(), rings::Error>;
    fn poll(&mut self);
    fn stop(&mut self) -> bool;
}

enum Backend {
    Intel(e1000::Controller<MappedRegisters>),
    Realtek8139(rtl8139::Controller),
    Realtek8168h(rtl8168::Controller),
    Virtio(virtio_net::Controller),
}

impl Backend {
    fn start(reference: Reference) -> Result<Self, StartError> {
        let device = reference.device;
        if !super::pci::message_interrupts_disabled(device) {
            return Err(StartError::Device);
        }
        match reference.kind {
            NicKind::E1000 => {
                let chip = e1000::Chip::from_pci(device.vendor_id, device.device_id)
                    .ok_or(StartError::Device)?;
                let mut registers = MappedRegisters::open(device).map_err(|error| {
                    if error == super::ProbeError::PciOwnership { StartError::Quarantined } else { StartError::Device }
                })?;
                if !registers.mask_legacy_irq() {
                    e1000::Registers::quarantine(&mut registers);
                    return Err(StartError::Quarantined);
                }
                e1000::Controller::start_packet(registers, chip).map(Self::Intel).map_err(|error| {
                    match error {
                        e1000::Error::NoMemory => StartError::NoMemory,
                        e1000::Error::Reset | e1000::Error::Stop => StartError::Quarantined,
                        _ => StartError::Device,
                    }
                })
            }
            NicKind::Rtl8139 => rtl8139::Controller::start(device).map(Self::Realtek8139),
            NicKind::Rtl8168 => rtl8168::Controller::start(device).map(Self::Realtek8168h),
            NicKind::VirtioNet => virtio_net::Controller::start(device).map(Self::Virtio),
            NicKind::Unknown => Err(StartError::Device),
        }
    }

    fn hardware(&self) -> &dyn Hardware {
        match self {
            Self::Intel(controller) => controller,
            Self::Realtek8139(controller) => controller,
            Self::Realtek8168h(controller) => controller,
            Self::Virtio(controller) => controller,
        }
    }

    fn hardware_mut(&mut self) -> &mut dyn Hardware {
        match self {
            Self::Intel(controller) => controller,
            Self::Realtek8139(controller) => controller,
            Self::Realtek8168h(controller) => controller,
            Self::Virtio(controller) => controller,
        }
    }
}

impl Hardware for e1000::Controller<MappedRegisters> {
    fn mac(&self) -> [u8; 6] { self.mac() }
    fn link_up(&mut self) -> bool { self.link_up() }
    fn failed(&self) -> bool { self.failed() }
    fn counters(&self) -> &rings::Counters { self.counters() }
    fn rx_drops(&self) -> u64 { self.rx_drops() }
    fn tx_errors(&self) -> u64 { self.tx_errors() }
    fn tx_ready(&self) -> bool { self.tx_ready() }
    fn rx_frame(&self, index: usize) -> Option<&[u8]> { self.rx_frame(index) }
    fn consume_rx(&mut self, count: usize) { self.consume_rx(count) }
    fn submit_packet(&mut self, frame: &[u8]) -> Result<(), rings::Error> {
        self.submit_packet(frame)
    }
    fn poll(&mut self) { self.poll_packet() }
    fn stop(&mut self) -> bool { self.stop().is_ok() }
}

struct IrqSource {
    line: u8,
    base: usize,
    cause: u32,
}

// A mapped base is published and removed under session -> source order. The
// hard IRQ holds only this leaf and never touches controller DMA or session
// state. Stop masks the device and removes the source before dropping MMIO.
static IRQ_SOURCES: IrqSafeSpinLock<[Option<IrqSource>; MAX_NICS]> =
    IrqSafeSpinLock::new([const { None }; MAX_NICS]);

struct Owner {
    generation: u64,
    state: State,
}

impl Owner {
    const fn idle() -> Self {
        Self {
            generation: 0,
            state: State::Idle,
        }
    }

    fn active(&mut self, generation: u64) -> Result<&mut Session, i64> {
        if self.generation == generation {
            match &mut self.state {
                State::Active(session) => return Ok(session),
                State::Quarantined => return Err(EIO),
                State::Idle | State::Opening | State::Closing => {}
            }
        }
        Err(EPIPE)
    }
}

enum State {
    Idle,
    Opening,
    Active(Session),
    Closing,
    Quarantined,
}

struct Session {
    controller: Backend,
    route: Option<LegacyRoute>,
    rx_reserved: bool,
}

#[derive(Default)]
pub(crate) struct Info {
    pub mac: [u8; 6],
    pub link_up: bool,
    pub rx_packets: u64,
    pub rx_bytes: u64,
    pub rx_dropped: u64,
    pub tx_packets: u64,
    pub tx_bytes: u64,
    pub tx_errors: u64,
    pub next_record: usize,
}

pub(crate) struct Reservation {
    pub bytes: usize,
    count: usize,
    generation: u64,
}

fn slot_of(generation: u64) -> Option<usize> {
    let tag = (generation >> 56) as usize;
    tag.checked_sub(1).filter(|&idx| idx < MAX_NICS)
}

pub(super) fn clear_discovery() {
    *REFERENCES.lock() = [None; MAX_NICS];
}

pub(super) fn discover(index: usize, device: PciDevice, kind: NicKind, mac: [u8; 6], link_up: bool) {
    if index < MAX_NICS {
        REFERENCES.lock()[index] = Some(Reference { device, kind, mac, link_up });
    }
}

fn interface(index: usize) -> Result<Reference, i64> {
    if index >= MAX_NICS {
        return Err(EOPNOTSUPP);
    }
    REFERENCES.lock()[index].ok_or_else(|| {
        if super::snapshot().total_nics == 0 { ENOENT } else { EOPNOTSUPP }
    })
}

pub(crate) fn supports(index: usize) -> Result<(), i64> {
    interface(index).map(|_| ())
}

pub(crate) fn info(index: usize, generation: u64) -> Result<Info, i64> {
    let reference = interface(index)?;
    let mut owners = SESSIONS.lock();
    let owner = &mut owners[index];
    let owns_queue = owner.generation == generation;
    match &mut owner.state {
        State::Quarantined => Err(EIO),
        State::Active(session) => {
            let controller = session.controller.hardware_mut();
            let link_up = controller.link_up();
            let counters = controller.counters();
            Ok(Info {
                mac: controller.mac(),
                link_up,
                rx_packets: counters.rx_packets,
                rx_bytes: counters.rx_bytes,
                rx_dropped: controller.rx_drops(),
                tx_packets: counters.tx_packets,
                tx_bytes: counters.tx_bytes,
                tx_errors: controller.tx_errors(),
                next_record: if owns_queue {
                    controller
                        .rx_frame(0)
                        .and_then(|frame| record_len(frame.len()).ok())
                        .unwrap_or(0)
                } else {
                    0
                },
            })
        }
        _ => Ok(Info {
            mac: reference.mac,
            link_up: reference.link_up,
            ..Info::default()
        }),
    }
}

pub(crate) fn open(index: usize) -> Result<u64, i64> {
    let reference = interface(index)?;
    let generation = {
        let mut owners = SESSIONS.lock();
        let owner = &mut owners[index];
        match owner.state {
            State::Idle => {}
            State::Quarantined => return Err(EIO),
            _ => return Err(EBUSY),
        }
        let seq = (owner.generation & ((1u64 << 56) - 1)).checked_add(1).ok_or(EIO)?;
        let generation = (((index as u64) + 1) << 56) | seq;
        owner.generation = generation;
        owner.state = State::Opening;
        generation
    };

    let device = reference.device;
    let started = Backend::start(reference);

    let mut owners = SESSIONS.lock();
    let owner = &mut owners[index];
    match started {
        Ok(mut controller) => {
            let mut route = None;
            if let Backend::Intel(intel) = &mut controller {
                let line = device.interrupt_line;
                // The 8254x QEMU models have the verified PIC routing. A PCI
                // Line byte alone does not establish a physical INTx route.
                if intel.registers().qemu_legacy && matches!(line, 10 | 11)
                    && (1..=4).contains(&device.interrupt_pin)
                {
                    let legacy_route = LegacyRoute::open(line);
                    let mut sources = IRQ_SOURCES.lock();
                    sources[index] = Some(IrqSource { line, base: intel.registers().base, cause: 0 });
                    super::pci::set_command(device, super::pci::command(device) & !super::PCI_INTX_DISABLE);
                    intel.enable_irq();
                    route = Some(legacy_route);
                }
            }
            let polled = route.is_none();
            owner.state = State::Active(Session {
                controller,
                route,
                rx_reserved: false,
            });
            ACTIVE_SESSIONS.fetch_add(1, Ordering::Release);
            crate::serial_write("[NET] packet queue driver=");
            crate::serial_write(super::driver_name(reference.kind));
            crate::serial_write(if polled { " mode=poll\r\n" } else { " mode=intx\r\n" });
            Ok(generation)
        }
        Err(error) => {
            owner.state = if error == StartError::Quarantined { State::Quarantined } else { State::Idle };
            Err(if error == StartError::NoMemory { ENOMEM } else { EIO })
        }
    }
}

pub(crate) fn close(generation: u64) {
    let _ = stop(generation);
}

pub(crate) fn reset(index: usize) -> Result<(), i64> {
    supports(index)?;
    let generation = {
        let owners = SESSIONS.lock();
        let owner = &owners[index];
        match owner.state {
            State::Active(_) => owner.generation,
            State::Quarantined => return Err(EIO),
            State::Idle => return Err(EPIPE),
            _ => return Err(EBUSY),
        }
    };
    stop(generation)
}

fn stop(generation: u64) -> Result<(), i64> {
    let slot = slot_of(generation).ok_or(EPIPE)?;
    let mut session = {
        let mut owners = SESSIONS.lock();
        let owner = &mut owners[slot];
        if generation != owner.generation || !matches!(owner.state, State::Active(_)) {
            return Err(EPIPE);
        }
        let State::Active(mut session) = core::mem::replace(&mut owner.state, State::Closing) else {
            unreachable!();
        };
        if session.route.is_some() {
            let mut sources = IRQ_SOURCES.lock();
            if let Backend::Intel(intel) = &mut session.controller {
                intel.mask_irq();
            }
            sources[slot] = None;
        }
        ACTIVE_SESSIONS.fetch_sub(1, Ordering::Release);
        session
    };
    crate::process::wake_poll_waiters();
    let stopped = session.controller.hardware_mut().stop();
    let Session { controller, route, .. } = session;
    drop(controller);
    drop(route);
    SESSIONS.lock()[slot].state = if stopped {
        State::Idle
    } else {
        State::Quarantined
    };
    if stopped { Ok(()) } else { Err(EIO) }
}

impl Session {
    fn ready(&self) -> u32 {
        let controller = self.controller.hardware();
        if controller.failed() {
            return ERROR | HANGUP;
        }
        let read = !self.rx_reserved && controller.rx_frame(0).is_some();
        let write = controller.tx_ready();
        (if read { READ } else { 0 }) | (if write { WRITE } else { 0 })
    }
}

pub(crate) fn ready(generation: u64) -> u32 {
    let Some(slot) = slot_of(generation) else {
        return HANGUP;
    };
    match SESSIONS.lock()[slot].active(generation) {
        Ok(session) => session.ready(),
        Err(EPIPE) => HANGUP,
        Err(_) => ERROR | HANGUP,
    }
}

pub(super) fn handle_irq(line: u8) -> bool {
    let mut handled = false;
    let mut pending = false;
    for source in IRQ_SOURCES.lock().iter_mut().flatten() {
        if source.line != line || source.cause != 0 {
            continue;
        }
        let cause = super::read32(source.base, e1000::ICR);
        if cause == 0 {
            continue;
        }
        if cause != u32::MAX {
            unsafe {
                crate::hal::mmio_write32((source.base + e1000::IMC) as *mut u32, u32::MAX);
            }
            // Acknowledge the PIC only after the posted mask reaches the NIC.
            let _ = super::read32(source.base, super::E1000_STATUS);
            handled = true;
        }
        source.cause = cause;
        pending = true;
    }
    if pending {
        crate::interrupts::defer_network_irq();
    }
    handled
}

pub(super) fn service_irqs() {
    let notify = {
        let mut owners = SESSIONS.lock();
        let mut notify = false;
        for (slot, owner) in owners.iter_mut().enumerate() {
            let State::Active(session) = &mut owner.state else {
                continue;
            };
            let cause = IRQ_SOURCES.lock()[slot]
                .as_mut()
                .map_or(0, |source| core::mem::take(&mut source.cause));
            if cause == 0 {
                continue;
            }
            let before = session.ready();
            let Backend::Intel(intel) = &mut session.controller else { continue };
            intel.service_irq(cause);
            let sources = IRQ_SOURCES.lock();
            if sources[slot].as_ref().is_some_and(|source| source.cause == 0)
                && !intel.failed()
            {
                intel.resume_irq();
            }
            drop(sources);
            notify |= session.ready() & !before != 0;
        }
        notify
    };
    if notify {
        crate::process::wake_poll_waiters();
    }
}

pub(super) fn service_polls() {
    if ACTIVE_SESSIONS.load(Ordering::Acquire) == 0 {
        return;
    }
    let Some(mut owners) = SESSIONS.try_lock() else { return };
    let mut notify = false;
    for (slot, owner) in owners.iter_mut().enumerate() {
        let State::Active(session) = &mut owner.state else { continue };
        if session.controller.hardware().failed() { continue; }
        let before = session.ready();
        if session.route.is_none() {
            session.controller.hardware_mut().poll();
        } else if let Backend::Intel(intel) = &mut session.controller {
            if !intel.watchdog_due() { continue; }
            // Same session -> source lock order as open, IRQ drain and stop.
            // Never consume a normal latched cause as watchdog evidence; the
            // pending deferred IRQ will service it at its usual boundary.
            let cause = {
                let sources = IRQ_SOURCES.lock();
                if sources[slot].as_ref().is_none_or(|source| source.cause != 0) {
                    continue;
                }
                intel.latch_watchdog()
            };
            intel.service_watchdog(cause);
            let sources = IRQ_SOURCES.lock();
            if sources[slot].as_ref().is_some_and(|source| source.cause == 0)
                && !intel.failed()
            {
                intel.resume_irq();
            }
        }
        notify |= session.ready() & !before != 0;
    }
    drop(owners);
    if notify {
        crate::process::wake_poll_waiters();
    }
}

pub(crate) fn transmit(generation: u64, records: Records<'_>) -> Result<usize, i64> {
    let slot = slot_of(generation).ok_or(EPIPE)?;
    let (result, notify) = {
        let mut owners = SESSIONS.lock();
        let session = owners[slot].active(generation)?;
        let before = session.ready();
        let controller = session.controller.hardware_mut();
        if controller.failed() {
            return Err(EIO);
        }
        let mut accepted = 0;
        let mut error = EAGAIN;
        for frame in records {
            let size = record_len(frame.len()).map_err(|_| EIO)?;
            match controller.submit_packet(frame) {
                Ok(()) => accepted += size,
                Err(rings::Error::Full) => break,
                Err(_) => {
                    error = EIO;
                    break;
                }
            }
        }
        let result = if accepted == 0 { Err(error) } else { Ok(accepted) };
        (result, session.ready() & !before != 0)
    };
    if notify {
        crate::process::wake_poll_waiters();
    }
    result
}

pub(crate) fn reserve(generation: u64, bytes: &mut [u8]) -> Result<Reservation, i64> {
    let slot = slot_of(generation).ok_or(EPIPE)?;
    let mut owners = SESSIONS.lock();
    let session = owners[slot].active(generation)?;
    let controller = session.controller.hardware();
    if controller.failed() {
        return Err(EIO);
    }
    if session.rx_reserved {
        return Err(EAGAIN);
    }
    let len = bytes.len().min(MAX_BATCH_LEN);
    let bytes = &mut bytes[..len];
    let mut reservation = Reservation { bytes: 0, count: 0, generation };
    for index in 0..MAX_RECORDS {
        let Some(frame) = controller.rx_frame(index) else {
            break;
        };
        let size = record_len(frame.len()).map_err(|_| EIO)?;
        if size > bytes.len() - reservation.bytes {
            if reservation.count == 0 {
                return Err(EFBIG);
            }
            break;
        }
        encode_record(frame, &mut bytes[reservation.bytes..]).map_err(|_| EIO)?;
        reservation.bytes += size;
        reservation.count += 1;
    }
    if reservation.count == 0 {
        return Err(EAGAIN);
    }
    session.rx_reserved = true;
    Ok(reservation)
}

pub(crate) fn finish(generation: u64, reservation: Reservation, consume: bool) -> Result<(), i64> {
    if reservation.generation != generation {
        return Err(EPIPE);
    }
    let slot = slot_of(generation).ok_or(EPIPE)?;
    let (notify, result) = {
        let mut owners = SESSIONS.lock();
        let session = owners[slot].active(generation)?;
        debug_assert!(session.rx_reserved);
        session.rx_reserved = false;
        let controller = session.controller.hardware_mut();
        if controller.failed() {
            (false, Err(EIO))
        } else {
            if consume {
                controller.consume_rx(reservation.count);
            }
            (controller.rx_frame(0).is_some(), Ok(()))
        }
    };
    if notify {
        crate::process::wake_poll_waiters();
    }
    result
}
