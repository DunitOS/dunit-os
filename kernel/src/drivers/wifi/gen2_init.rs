//! Command and notification exchange after Intel Gen2 firmware ALIVE.

use super::{
    alive::{self, Packet, ReceiveStep, RxRing},
    command::{self, CommandId, CommandQueue},
    nvm, radio,
    registers::{self, Registers},
};
use core::fmt;

const PHASE_US: u32 = 2_000_000;
const POLL_US: u32 = 50;
const RX_DESCRIPTOR_BUDGET: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Step {
    Idle,
    Progress,
    WaitExpired,
    Notification(Packet),
    Reply { command: CommandId, packet: Packet },
}

enum Receive {
    Step(ReceiveStep),
    Expired,
}

#[derive(Debug)]
pub(super) enum Error {
    Registers(registers::Error),
    Receive(alive::Error),
    Command(CommandId, command::Error),
    CommandTimeout(CommandId),
    InitCompleteTimeout,
    NotificationWaitBusy,
    #[cfg(test)]
    ContextOwnerUsed,
    NoNotificationWait,
    Nvm(nvm::Error),
    ThermalKill,
    Poisoned,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Registers(error) => write!(f, "registers={error:?}"),
            Self::Receive(error) => write!(f, "receive={error:?}"),
            Self::Command(cmd, error) => {
                write!(f, "command={:02x}:{:02x} {error:?}", cmd.group, cmd.opcode)
            }
            Self::CommandTimeout(cmd) => {
                write!(f, "command={:02x}:{:02x} timeout", cmd.group, cmd.opcode)
            }
            Self::InitCompleteTimeout => f.write_str("init-complete=timeout"),
            Self::NotificationWaitBusy => f.write_str("notification-wait=busy"),
            #[cfg(test)]
            Self::ContextOwnerUsed => f.write_str("firmware=context-owner-used"),
            Self::NoNotificationWait => f.write_str("notification-wait=inactive"),
            Self::Nvm(error) => write!(f, "nvm={error:?}"),
            Self::ThermalKill => f.write_str("firmware=thermal-kill"),
            Self::Poisoned => f.write_str("firmware=session-poisoned"),
        }
    }
}

pub(super) struct Session<'a, R> {
    io: &'a mut R,
    rx: &'a mut RxRing,
    queue: &'a mut CommandQueue,
    payload: [u8; alive::BUFFER_BYTES],
    init_complete: bool,
    waiting_notification: bool,
    #[cfg(test)]
    context_owner_claimed: bool,
    poisoned: bool,
}

impl<'a, R: Registers> Session<'a, R> {
    pub(super) fn after_alive(
        io: &'a mut R,
        rx: &'a mut RxRing,
        queue: &'a mut CommandQueue,
    ) -> Result<Self, Error> {
        let producer = rx.extend_for_commands().map_err(Error::Receive)?;
        registers::publish_rx(io, producer).map_err(Error::Registers)?;
        Ok(Self {
            io,
            rx,
            queue,
            payload: [0; alive::BUFFER_BYTES],
            init_complete: false,
            waiting_notification: false,
            #[cfg(test)]
            context_owner_claimed: false,
            poisoned: false,
        })
    }

    pub(super) fn read_nvm(
        &mut self,
        nvm_v4: bool,
        lar_supported: bool,
    ) -> Result<(nvm::Info, [u8; 6]), Error> {
        self.ensure_healthy()?;
        let result = self.read_nvm_inner(nvm_v4, lar_supported);
        if result.is_err() { self.poisoned = true; }
        result
    }

    fn read_nvm_inner(&mut self, nvm_v4: bool, lar_supported: bool) -> Result<(nvm::Info, [u8; 6]), Error> {
        self.send_init(nvm::INIT_CONFIG)?;
        self.send_init(nvm::NVM_COMPLETE)?;
        self.await_init_complete()?;
        let info = nvm::parse_info(self.send_init(nvm::GET_INFO)?, nvm_v4, lar_supported)
            .map_err(Error::Nvm)?;

        self.io.begin_phase(PHASE_US);
        let mac = registers::with_mac(self.io, |io| Ok(nvm::read_mac(|offset| io.read32(offset))))
            .map_err(Error::Registers)?
            .map_err(Error::Nvm)?;
        Ok((info, mac))
    }

    pub(super) fn command(&mut self, id: CommandId, body: &[u8]) -> Result<&[u8], Error> {
        self.exchange(id, body, |_, _| {})
    }

    fn ensure_healthy(&self) -> Result<(), Error> {
        if self.poisoned { Err(Error::Poisoned) } else { Ok(()) }
    }

    /// A new private protocol owner may take this session only at an idle
    /// command/notification boundary. It must keep exclusive ownership.
    #[cfg(test)]
    pub(super) fn claim_context_owner(&mut self) -> Result<(), Error> {
        self.ensure_healthy()?;
        if let Some(id) = self.queue.pending_id() {
            return Err(Error::Command(id, command::Error::Busy));
        }
        if self.waiting_notification {
            return Err(Error::NotificationWaitBusy);
        }
        // One qualification lifecycle per ALIVE session, even after a clean
        // removal: do not permit stale context replies across incarnations.
        if self.context_owner_claimed {
            return Err(Error::ContextOwnerUsed);
        }
        self.context_owner_claimed = true;
        Ok(())
    }

    /// Publish once. Busy never changes the outstanding command's deadline
    /// or DMA ownership; a timeout deliberately leaves the pending buffer pinned.
    pub(super) fn submit_command(&mut self, id: CommandId, body: &[u8]) -> Result<(), Error> {
        self.ensure_healthy()?;
        if self.queue.pending_id().is_some() || self.waiting_notification {
            return Err(Error::Command(id, command::Error::Busy));
        }
        self.io.begin_phase(PHASE_US);
        if let Err(error) = registers::poll_interrupts(self.io) {
            self.poisoned = true;
            return Err(Error::Registers(error));
        }
        let producer = self.queue.submit(id, body).map_err(|e| Error::Command(id, e))?;
        self.io.write32(command::DOORBELL, producer);
        Ok(())
    }

    /// Bounded worker step, no sleeps and no implicit deadline reset. With no
    /// outstanding command or notification wait, idle notifications remain
    /// observable indefinitely.
    pub(super) fn step(&mut self) -> Result<Step, Error> {
        self.ensure_healthy()?;
        let pending = self.queue.pending_id();
        match self.receive_once(pending.is_some() || self.waiting_notification)? {
            Receive::Expired => {
                if let Some(id) = pending {
                    self.poisoned = true;
                    return Err(Error::CommandTimeout(id));
                }
                self.waiting_notification = false;
                Ok(Step::WaitExpired)
            }
            Receive::Step(ReceiveStep::Idle) => Ok(Step::Idle),
            Receive::Step(ReceiveStep::Progress) => Ok(Step::Progress),
            Receive::Step(ReceiveStep::Packet(packet)) => {
                if let Some(id) = pending {
                    match self.queue.complete(packet.opcode, packet.group, packet.sequence) {
                        Ok(true) => return Ok(Step::Reply { command: id, packet }),
                        Ok(false) => {},
                        Err(error) => {
                            self.poisoned = true;
                            return Err(Error::Command(id, error));
                        }
                    }
                }
                Ok(Step::Notification(packet))
            }
        }
    }

    pub(super) fn payload(&self, packet: Packet) -> &[u8] {
        &self.payload[..packet.payload_len]
    }

    /// Diagnostic synchronous wrapper over the same worker's single steps.
    pub(super) fn exchange(
        &mut self,
        id: CommandId,
        body: &[u8],
        mut observe: impl FnMut(Packet, &[u8]),
    ) -> Result<&[u8], Error> {
        self.submit_command(id, body)?;
        loop {
            match self.step()? {
                Step::Reply { command, packet } if command == id => return Ok(self.payload(packet)),
                Step::Reply { command, .. } => {
                    self.poisoned = true;
                    return Err(Error::Command(command, command::Error::Busy));
                }
                Step::Notification(packet) => observe(packet, self.payload(packet)),
                Step::Progress => {}
                Step::WaitExpired => {
                    self.poisoned = true;
                    return Err(Error::CommandTimeout(id));
                }
                Step::Idle => {
                    if !self.io.delay_us(POLL_US) {
                        self.poisoned = true;
                        return Err(Error::CommandTimeout(id));
                    }
                }
            }
        }
    }

    /// Own the phase clock after an ACK until the caller observes its
    /// notification. No new command or second wait may reset this deadline.
    pub(super) fn begin_notification_wait(&mut self, timeout_us: u32) -> Result<(), Error> {
        self.ensure_healthy()?;
        if let Some(id) = self.queue.pending_id() {
            return Err(Error::Command(id, command::Error::Busy));
        }
        if self.waiting_notification {
            return Err(Error::NotificationWaitBusy);
        }
        self.io.begin_phase(timeout_us);
        self.waiting_notification = true;
        Ok(())
    }

    pub(super) fn finish_notification_wait(&mut self) -> Result<(), Error> {
        self.ensure_healthy()?;
        if !self.waiting_notification {
            return Err(Error::NoNotificationWait);
        }
        self.waiting_notification = false;
        Ok(())
    }

    /// A protocol timeout is not device teardown. The owner must stop the
    /// device before reusing a still-unresolved firmware operation/UID.
    pub(super) fn fence_unresolved_operation(&mut self) {
        self.poisoned = true;
    }

    pub(super) fn await_notification(
        &mut self,
        timeout_us: u32,
        mut observe: impl FnMut(Packet, &[u8]) -> bool,
    ) -> Result<bool, Error> {
        self.begin_notification_wait(timeout_us)?;
        loop {
            match self.step()? {
                Step::Notification(packet) => {
                    if observe(packet, self.payload(packet)) {
                        self.finish_notification_wait()?;
                        return Ok(true);
                    }
                }
                Step::Progress => {}
                Step::WaitExpired => return Ok(false),
                Step::Idle => {
                    if !self.io.delay_us(POLL_US) {
                        self.waiting_notification = false;
                        return Ok(false);
                    }
                }
                Step::Reply { command, .. } => {
                    self.poisoned = true;
                    return Err(Error::Command(command, command::Error::Busy));
                }
            }
        }
    }

    fn send_init(&mut self, request: nvm::Command) -> Result<&[u8], Error> {
        let id = CommandId {
            group: request.group,
            opcode: request.opcode,
            // WIDE_ID in Linux and iwx leaves byte 7 zero for these commands.
            version: 0,
        };
        self.command(id, &request.payload)
    }

    fn await_init_complete(&mut self) -> Result<(), Error> {
        self.io.begin_phase(PHASE_US);
        while !self.init_complete {
            if self.next_packet()?.is_none() {
                self.poisoned = true;
                return Err(Error::InitCompleteTimeout);
            }
        }
        Ok(())
    }

    fn receive_once(&mut self, deadline: bool) -> Result<Receive, Error> {
        self.ensure_healthy()?;
        let result = self.receive_inner(deadline);
        if result.is_err() { self.poisoned = true; }
        result
    }

    fn receive_inner(&mut self, deadline: bool) -> Result<Receive, Error> {
        registers::poll_interrupts(self.io).map_err(Error::Registers)?;
        if deadline && self.io.phase_expired() {
            return Ok(Receive::Expired);
        }
        let step = self.rx.poll_packet_bounded(&mut self.payload, RX_DESCRIPTOR_BUDGET)
            .map_err(Error::Receive)?;
        if let ReceiveStep::Packet(packet) = step {
            if (packet.group, packet.opcode) == radio::CT_KILL_NOTIFICATION {
                return Err(Error::ThermalKill);
            }
            self.init_complete |= packet.opcode == nvm::INIT_COMPLETE_OPCODE
                && packet.group == nvm::INIT_COMPLETE_GROUP;
        }
        if let Some(producer) = self.rx.restock_bounded(1) {
            registers::publish_rx(self.io, producer).map_err(Error::Registers)?;
        }
        Ok(Receive::Step(step))
    }

    fn next_packet(&mut self) -> Result<Option<Packet>, Error> {
        loop {
            match self.receive_once(true)? {
                Receive::Expired => return Ok(None),
                Receive::Step(ReceiveStep::Packet(packet)) => return Ok(Some(packet)),
                Receive::Step(ReceiveStep::Progress) => {}
                Receive::Step(ReceiveStep::Idle) => {
                    if !self.io.delay_us(POLL_US) {
                        return Ok(None);
                    }
                }
            }
        }
    }
}
