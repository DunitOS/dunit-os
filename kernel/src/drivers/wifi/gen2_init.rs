//! Command and notification exchange after Intel Gen2 firmware ALIVE.

use super::{
    alive::{self, Packet, RxRing},
    command::{self, CommandId, CommandQueue},
    nvm, radio,
    registers::{self, Registers},
};
use core::fmt;

const PHASE_US: u32 = 2_000_000;
const POLL_US: u32 = 50;

#[derive(Debug)]
pub(super) enum Error {
    Registers(registers::Error),
    Receive(alive::Error),
    Command(CommandId, command::Error),
    CommandTimeout(CommandId),
    InitCompleteTimeout,
    Nvm(nvm::Error),
    ThermalKill,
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
            Self::Nvm(error) => write!(f, "nvm={error:?}"),
            Self::ThermalKill => f.write_str("firmware=thermal-kill"),
        }
    }
}

pub(super) struct Session<'a, R> {
    io: &'a mut R,
    rx: &'a mut RxRing,
    queue: &'a mut CommandQueue,
    payload: [u8; alive::BUFFER_BYTES],
    init_complete: bool,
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
        })
    }

    pub(super) fn read_nvm(
        &mut self,
        nvm_v4: bool,
        lar_supported: bool,
    ) -> Result<(nvm::Info, [u8; 6]), Error> {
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

    /// Dispatch unrelated packets even if they arrive before the command reply.
    pub(super) fn exchange(
        &mut self,
        id: CommandId,
        body: &[u8],
        mut observe: impl FnMut(Packet, &[u8]),
    ) -> Result<&[u8], Error> {
        self.io.begin_phase(PHASE_US);
        registers::poll_interrupts(self.io).map_err(Error::Registers)?;
        let producer = self
            .queue
            .submit(id, body)
            .map_err(|error| Error::Command(id, error))?;
        self.io.write32(command::DOORBELL, producer);
        while let Some(packet) = self.next_packet()? {
            if self
                .queue
                .complete(packet.opcode, packet.group, packet.sequence)
                .map_err(|error| Error::Command(id, error))?
            {
                return Ok(&self.payload[..packet.payload_len]);
            }
            observe(packet, &self.payload[..packet.payload_len]);
        }
        Err(Error::CommandTimeout(id))
    }

    pub(super) fn await_notification(
        &mut self,
        timeout_us: u32,
        mut observe: impl FnMut(Packet, &[u8]) -> bool,
    ) -> Result<bool, Error> {
        self.io.begin_phase(timeout_us);
        while let Some(packet) = self.next_packet()? {
            if observe(packet, &self.payload[..packet.payload_len]) {
                return Ok(true);
            }
        }
        Ok(false)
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
                return Err(Error::InitCompleteTimeout);
            }
        }
        Ok(())
    }

    fn next_packet(&mut self) -> Result<Option<Packet>, Error> {
        loop {
            registers::poll_interrupts(self.io).map_err(Error::Registers)?;
            // A busy receive ring must not make any firmware wait indefinite.
            if self.io.phase_expired() {
                return Ok(None);
            }
            let packet = self
                .rx
                .poll_packet(&mut self.payload)
                .map_err(Error::Receive)?;
            if packet
                .is_some_and(|packet| (packet.group, packet.opcode) == radio::CT_KILL_NOTIFICATION)
            {
                return Err(Error::ThermalKill);
            }
            if let Some(producer) = self.rx.restock() {
                registers::publish_rx(self.io, producer).map_err(Error::Registers)?;
            }
            if let Some(packet) = packet {
                // Firmware can place the notification before the command reply.
                self.init_complete |= packet.opcode == nvm::INIT_COMPLETE_OPCODE
                    && packet.group == nvm::INIT_COMPLETE_GROUP;
                return Ok(Some(packet));
            }
            if !self.io.delay_us(POLL_US) {
                return Ok(None);
            }
        }
    }
}
