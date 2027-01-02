//! Conservative Intel 22000 Gen2 single-frame TX-completion ledger (API 77).
//!
//! Pure parser/ownership bookkeeping only. No queue-allocation command, TX
//! descriptor, register, doorbell, DMA access or transmission is implemented.
//! The caller of any later integration must prove a fresh queue and RX session;
//! this ledger cannot substitute for verified hardware quiescence.

use super::{alive::Packet, firmware::TxLayoutWitness};

// Linux v6.15 cfg/22000.c and iwl-trans.h.
const RING_INDEX_COUNT: u16 = 256;
const MAX_TVQM_QUEUES: u16 = 512;
const HOST_COMMAND_QUEUE: u16 = 0;

// The scheduler's DATA_PATH_GROUP command and legacy TX RX dispatch ID.
// Note: TX's version table is LONG_GROUP 1 even though RX is group 0.
const SCD_CONFIG_OPCODE: u8 = 0x17;
const DATA_PATH_GROUP: u8 = 5;
const TX_OPCODE: u8 = 0x1c;
const LEGACY_GROUP: u8 = 0;

const SCD_REPLY_BYTES: usize = 8; // TX_QUEUE_CFG_RSP_API_S_VER_2
const SINGLE_REPLY_BYTES: usize = 48; // v7 (40 prefix + 4 status + 4 SCD SSN)
const FRAME_COUNT_OFFSET: usize = 0;
const RETRIES_OFFSET: usize = 3;
const TX_QUEUE_OFFSET: usize = 36;
const TX_STATUS_OFFSET: usize = 40;
const SCD_SSN_OFFSET: usize = 44;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    UnsupportedFirmware,
    AllocationHeader,
    AllocationLength(usize),
    AllocationFlags(u16),
    AllocationReserved(u16),
    InvalidQueue(u16),
    InvalidIndex(u32),
    Busy,
    Poisoned,
    IndexSpaceExhausted,
    CompletionLength(usize),
    FrameCount(u8),
    NonterminalStatus(u8),
    NoPendingDescriptor,
    UnexpectedSsn { expected: u8, observed: u8 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TxOutcome {
    Success,
    DirectDone,
    Failed(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Retired {
    /// Logical ring index whose ownership may return to the host.
    pub(super) index: u8,
    /// Successful retirement is not necessarily successful transmission.
    pub(super) outcome: TxOutcome,
    pub(super) retries: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Observation {
    OtherPacket,
    Retired(Retired),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Completion {
    queue: u16,
    next_index: u8,
    outcome: TxOutcome,
    retries: u8,
}

/// Conservative single-pending-TFD ledger. The logical Gen2 ring has 256
/// pointer values; actual descriptor backing and the queue window are outside
/// this component. Never reissue a slot within one ledger, so late duplicates
/// within this session cannot hand back an index belonging to a later wrap.
#[derive(Debug)]
pub(super) struct Ledger {
    queue: u16,
    next_index: u8,
    published: u16,
    pinned: Option<u8>,
    poisoned: bool,
}

impl Ledger {
    /// Validate the shape of an already matched SCD add response and record
    /// its starting pointer. command_index is the actual pending queue-0
    /// command index; the future transport must already have matched the
    /// correct ADD transaction and proved that the queue ID is unowned and
    /// the device/RX session is fresh. No hardware action takes place here.
    pub(super) fn from_allocation_reply(
        layout: Option<TxLayoutWitness>,
        command_index: u8,
        packet: Packet,
        payload: &[u8],
    ) -> Result<Self, Error> {
        if layout != Some(TxLayoutWitness::V7SingleFrameQueueV2) {
            return Err(Error::UnsupportedFirmware);
        }
        if packet.opcode != SCD_CONFIG_OPCODE
            || packet.group != DATA_PATH_GROUP
            || packet.sequence != u16::from(command_index)
        {
            return Err(Error::AllocationHeader);
        }
        if packet.payload_len != payload.len() || payload.len() != SCD_REPLY_BYTES {
            return Err(Error::AllocationLength(payload.len()));
        }
        let queue = le16(&payload[..2]);
        validate_queue(queue)?;
        let flags = le16(&payload[2..4]);
        if flags != 0 {
            return Err(Error::AllocationFlags(flags));
        }
        let reserved = le16(&payload[6..8]);
        if reserved != 0 {
            return Err(Error::AllocationReserved(reserved));
        }
        let next_index = logical_index(u32::from(le16(&payload[4..6])))?;
        Ok(Self {
            queue,
            next_index,
            published: 0,
            pinned: None,
            poisoned: false,
        })
    }

    /// Reserve exactly one logical slot before any later DMA publication.
    /// This does not publish; if external publication cannot be proven safe,
    /// the caller must poison the ledger, not clear the reservation.
    pub(super) fn reserve_for_publication(&mut self) -> Result<u8, Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        if self.pinned.is_some() {
            return Err(Error::Busy);
        }
        if self.published == RING_INDEX_COUNT {
            return Err(Error::IndexSpaceExhausted);
        }
        let index = self.next_index;
        self.next_index = index.wrapping_add(1);
        self.published += 1;
        self.pinned = Some(index);
        Ok(index)
    }

    /// A timeout, malformed matching response, or failed publication
    /// invalidates this ledger. A pending slot stays reserved. There is no
    /// clear/reset method: only an external verified device stop can retire
    /// the backing DMA and permit a newly qualified session.
    pub(super) fn poison(&mut self) {
        self.poisoned = true;
    }

    /// Adoption into a context owner is allowed only for a newly allocated,
    /// unused ledger. A poisoned or previously used queue cannot be recycled.
    pub(super) fn ready_for_adoption(&self) -> bool {
        !self.poisoned && self.pinned.is_none() && self.published == 0
    }

    pub(super) fn pinned_index(&self) -> Option<u8> {
        self.pinned
    }

    pub(super) fn observe(
        &mut self,
        packet: Packet,
        payload: &[u8],
    ) -> Result<Observation, Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        // Match the exact RX dispatch used by Linux and OpenBSD. Do not treat
        // arbitrary host-command responses as data TX completions.
        if packet.group != LEGACY_GROUP || packet.opcode != TX_OPCODE {
            return Ok(Observation::OtherPacket);
        }
        let completion = match parse_completion(packet, payload) {
            Ok(completion) => completion,
            Err(error) => {
                self.poison();
                return Err(error);
            }
        };
        if completion.queue != self.queue {
            return Ok(Observation::OtherPacket);
        }
        let Some(index) = self.pinned else {
            self.poison();
            return Err(Error::NoPendingDescriptor);
        };
        if completion.next_index != self.next_index {
            self.poison();
            return Err(Error::UnexpectedSsn {
                expected: self.next_index,
                observed: completion.next_index,
            });
        }
        self.pinned = None;
        Ok(Observation::Retired(Retired {
            index,
            outcome: completion.outcome,
            retries: completion.retries,
        }))
    }
}

/// TX response v7 has the same packed body as Linux's v6/v8 response.
/// The SCD SSN follows the single four-byte status entry. Do not interpret
/// the packet header sequence as the data queue: Gen2 uses tx_queue in the
/// response body (mvm/tx.c). Nor use seq_ctl: firmware may misreport it when
/// a frame fails, and it is an 802.11 sequence rather than a TFD index.
fn parse_completion(packet: Packet, payload: &[u8]) -> Result<Completion, Error> {
    if packet.payload_len != payload.len() || payload.len() != SINGLE_REPLY_BYTES {
        return Err(Error::CompletionLength(payload.len()));
    }
    let frame_count = payload[FRAME_COUNT_OFFSET];
    if frame_count != 1 {
        return Err(Error::FrameCount(frame_count));
    }
    let queue = le16(&payload[TX_QUEUE_OFFSET..TX_QUEUE_OFFSET + 2]);
    validate_queue(queue)?;
    let raw_ssn = le32(&payload[SCD_SSN_OFFSET..SCD_SSN_OFFSET + 4]);
    let next_index = logical_index(raw_ssn)?;
    let status = (le16(&payload[TX_STATUS_OFFSET..TX_STATUS_OFFSET + 2]) & 0xff) as u8;
    let outcome = match status {
        0x01 => TxOutcome::Success,
        0x02 => TxOutcome::DirectDone,
        0x81..=0x92 => TxOutcome::Failed(status),
        // Other statuses (including documented 0x40..=0x44 postpone)
        // are not considered terminal ownership proof in this narrow lane.
        _ => return Err(Error::NonterminalStatus(status)),
    };
    Ok(Completion {
        queue,
        next_index,
        outcome,
        retries: payload[RETRIES_OFFSET],
    })
}

fn validate_queue(queue: u16) -> Result<(), Error> {
    if queue == HOST_COMMAND_QUEUE || queue >= MAX_TVQM_QUEUES {
        Err(Error::InvalidQueue(queue))
    } else {
        Ok(())
    }
}

fn logical_index(raw: u32) -> Result<u8, Error> {
    // Linux extracts a 12-bit SCD SSN on 22000 and masks to the queue's
    // pointer space; OpenBSD requires the raw index < max_tfd_queue_size.
    // Accept only their unambiguous intersection here. Unexpected high
    // bits must never alias a pending descriptor by modulo arithmetic.
    if raw < u32::from(RING_INDEX_COUNT) {
        Ok(raw as u8)
    } else {
        Err(Error::InvalidIndex(raw))
    }
}

fn le16(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}

fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}
