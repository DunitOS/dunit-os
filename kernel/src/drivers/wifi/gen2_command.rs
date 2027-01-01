//! Intel AX200 and AX201 Gen2 host commands for firmware API 77.
//!
//! The wide command header follows Intel iwlwifi's pcie/tx-gen2.c and
//! fw/api/cmdhdr.h. The legacy group and response flag
//! handling follow OpenBSD iwx. Keep the DMA allocation reserved until
//! the transport has stopped and confirmed device quiescence.

use super::context::{COMMAND_BYTES, COMMAND_ENTRIES};
use core::{
    ptr::{self, NonNull},
    sync::atomic::{fence, Ordering},
};
#[path = "gen2_tfh.rs"]
pub(super) mod tfh;
use tfh::{Transfer, DESCRIPTOR_BYTES, FIRST_TB_BYTES};

pub(super) const PAYLOAD_BYTES: usize = 4096;
pub(super) const DOORBELL: usize = 0x460; // HBUS_TARG_WRPTR

const COMMAND_QUEUE: u8 = 0;
const HEADER_BYTES: usize = 8;
const DMA32_END: u64 = 1 << 32;
const LEGACY_GROUP: u8 = 0;
const LONG_GROUP: u8 = 1;
const COMMAND_FAILED: u8 = 0x40;

const _: () = assert!(COMMAND_BYTES == COMMAND_ENTRIES * DESCRIPTOR_BYTES);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct CommandId {
    pub(super) opcode: u8,
    pub(super) group: u8,
    pub(super) version: u8,
}

impl CommandId {
    fn wire_group(self) -> u8 {
        if self.group == LEGACY_GROUP {
            LONG_GROUP
        } else {
            self.group
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    InvalidDma,
    InvalidGroup,
    PayloadTooLong,
    Busy,
    FirmwareRejected,
}

struct Pending {
    id: CommandId,
    sequence: u16,
}

/// The context-backed queue and one command buffer, reused only after a reply.
pub(super) struct CommandQueue {
    descriptors: NonNull<u8>,
    payload: NonNull<u8>,
    payload_phys: u64,
    next_index: u8,
    pending: Option<Pending>,
}

impl CommandQueue {
    /// Initialize the command ring and its DMA buffer before firmware start.
    ///
    /// # Safety
    /// Each virtual and physical pair that passes the address checks must
    /// describe the same pinned, coherent DMA range with exclusive CPU
    /// ownership. The descriptors need `COMMAND_BYTES` bytes and the payload
    /// needs `PAYLOAD_BYTES` bytes. Preserve both mappings through queue use
    /// and until verified quiescence.
    pub(super) unsafe fn prepare(
        desc_virt: *mut u8,
        desc_phys: u64,
        payload_virt: *mut u8,
        payload_phys: u64,
    ) -> Result<Self, Error> {
        let descriptors = NonNull::new(desc_virt).ok_or(Error::InvalidDma)?;
        let payload = NonNull::new(payload_virt).ok_or(Error::InvalidDma)?;
        let (desc_end, desc_phys_end) =
            checked_dma_ends(desc_virt, desc_phys, COMMAND_BYTES, DESCRIPTOR_BYTES)?;
        let (payload_end, payload_phys_end) =
            checked_dma_ends(payload_virt, payload_phys, PAYLOAD_BYTES, PAYLOAD_BYTES)?;
        let virtual_overlap =
            (desc_virt as usize) < payload_end && (payload_virt as usize) < desc_end;
        let physical_overlap = desc_phys < payload_phys_end && payload_phys < desc_phys_end;
        if virtual_overlap || physical_overlap {
            return Err(Error::InvalidDma);
        }

        unsafe {
            ptr::write_bytes(desc_virt, 0, COMMAND_BYTES);
            ptr::write_bytes(payload_virt, 0, PAYLOAD_BYTES);
        }
        Ok(Self {
            descriptors,
            payload,
            payload_phys,
            next_index: 0,
            pending: None,
        })
    }

    pub(super) fn pending_id(&self) -> Option<CommandId> {
        self.pending.as_ref().map(|p| p.id)
    }

    /// Stage a command and return the value to write to `DOORBELL`.
    /// A timed-out command retains its buffer until a reply or device stop.
    pub(super) fn submit(&mut self, id: CommandId, body: &[u8]) -> Result<u32, Error> {
        if self.pending.is_some() {
            return Err(Error::Busy);
        }
        if id.group & COMMAND_FAILED != 0 {
            return Err(Error::InvalidGroup);
        }
        if body.len() > PAYLOAD_BYTES - HEADER_BYTES {
            return Err(Error::PayloadTooLong);
        }
        let length = HEADER_BYTES + body.len();
        // TB0 includes the command header and scratch bytes. Its backing page
        // is contiguous, writable by TFH and aligned beyond the 64-byte stride
        // used for TB0 buffers by iwlwifi.
        let first = Transfer {
            address: self.payload_phys,
            length: length.min(FIRST_TB_BYTES),
        };
        let descriptor = if length > first.length {
            let rest = Transfer {
                address: self.payload_phys + first.length as u64,
                length: length - first.length,
            };
            tfh::encode(&[first, rest])
        } else {
            tfh::encode(&[first])
        }
        .map_err(|_| Error::InvalidDma)?;

        // The doorbell and sequence use the full 8-bit index. Firmware maps
        // that index into the 32-descriptor window advertised in the context.
        let slot = usize::from(self.next_index) & (COMMAND_ENTRIES - 1);
        let sequence = u16::from_le_bytes([self.next_index, COMMAND_QUEUE]);
        let [length_lo, length_hi] = (body.len() as u16).to_le_bytes();
        let header = [
            id.opcode,
            id.wire_group(),
            self.next_index,
            COMMAND_QUEUE,
            length_lo,
            length_hi,
            0,
            id.version,
        ];
        // The device can access this descriptor and payload after the caller
        // rings the doorbell. The prior command's response ends DMA use.
        unsafe {
            let payload = self.payload.as_ptr();
            let slot = self.descriptors.as_ptr().add(slot * DESCRIPTOR_BYTES);
            ptr::copy_nonoverlapping(header.as_ptr(), payload, HEADER_BYTES);
            ptr::copy_nonoverlapping(body.as_ptr(), payload.add(HEADER_BYTES), body.len());
            ptr::copy_nonoverlapping(descriptor.as_ptr(), slot, DESCRIPTOR_BYTES);
        }
        self.pending = Some(Pending { id, sequence });
        self.next_index = self.next_index.wrapping_add(1);
        fence(Ordering::SeqCst);
        Ok((u32::from(COMMAND_QUEUE) << 16) | u32::from(self.next_index))
    }

    /// Retire a matched firmware response from the adapter's RX queue.
    /// Unsolicited packets and replies for other commands leave DMA reserved.
    pub(super) fn complete(&mut self, opcode: u8, group: u8, sequence: u16) -> Result<bool, Error> {
        let Some(pending) = &self.pending else {
            return Ok(false);
        };
        // Legacy commands use the long transmit header. Recognize either
        // legacy group encoding in a matching short response header.
        let reply_group = group & !COMMAND_FAILED;
        if sequence != pending.sequence
            || opcode != pending.id.opcode
            || (reply_group != pending.id.wire_group() && reply_group != pending.id.group)
        {
            return Ok(false);
        }
        self.pending = None;
        if group & COMMAND_FAILED != 0 {
            return Err(Error::FirmwareRejected);
        }
        Ok(true)
    }
}

fn checked_dma_ends(
    virt: *mut u8,
    phys: u64,
    bytes: usize,
    align: usize,
) -> Result<(usize, u64), Error> {
    let virt = virt as usize;
    let virt_end = virt.checked_add(bytes).ok_or(Error::InvalidDma)?;
    let phys_end = phys.checked_add(bytes as u64).ok_or(Error::InvalidDma)?;
    if virt % align != 0 || phys == 0 || phys % align as u64 != 0 || phys_end > DMA32_END {
        return Err(Error::InvalidDma);
    }
    Ok((virt_end, phys_end))
}
