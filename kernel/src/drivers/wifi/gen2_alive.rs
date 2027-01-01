//! Intel Gen2 firmware RX queue for ALIVE v6 and API 77 diagnostics.
//!
//! Queue and notification layouts follow Linux iwlwifi (pcie/rx.c,
//! iwl-fh.h, iwl-trans.h, fw/api/alive.h) and OpenBSD iwx's initial
//! eight-buffer publication after the RFH-ready interrupt.

use core::{
    ptr::{self, NonNull},
    sync::atomic::{fence, Ordering},
};

pub(super) const RING_ENTRIES: usize = 512;
pub(super) const BUFFER_BYTES: usize = 4096;
const PUBLISH_BATCH: u16 = 8;
pub(super) const PUBLISH_INDEX: u16 = PUBLISH_BATCH;
const COMMAND_PUBLISH_INDEX: u16 = RING_ENTRIES as u16 - PUBLISH_BATCH;
const RING_MASK: u16 = RING_ENTRIES as u16 - 1;
const WORD_BITS: usize = u64::BITS as usize;
const BITMAP_WORDS: usize = RING_ENTRIES / WORD_BITS;

const FREE_DESC_BYTES: usize = 8;
const USED_DESC_BYTES: usize = 4;
const USED_OFFSET: usize = RING_ENTRIES * FREE_DESC_BYTES;
const STATUS_OFFSET: usize = USED_OFFSET + RING_ENTRIES * USED_DESC_BYTES;
const STATUS_BYTES: usize = 12;
const BUFFERS_OFFSET: usize = (STATUS_OFFSET + STATUS_BYTES).next_multiple_of(BUFFER_BYTES);
pub(super) const DMA_BYTES: usize = BUFFERS_OFFSET + RING_ENTRIES * BUFFER_BYTES;

const VID_MASK: u32 = 0x0fff;
const VID_GENERATION_MASK: u8 = (VID_MASK / RING_ENTRIES as u32) as u8;
const RX_LENGTH_MASK: u32 = 0x3fff;
const RX_QUEUE_MASK: u32 = 0x003f_0000;
const RX_END_MARKER: u32 = 0x5555_0000;
const LENGTH_BYTES: usize = 4;
const PACKET_HEADER_BYTES: usize = LENGTH_BYTES + 4;
const PACKET_ALIGN: usize = 64;
const ALIVE_OPCODE: u8 = 1;
const LEGACY_GROUP: u8 = 0;
const ALIVE_V6_BYTES: usize = 144;
const ALIVE_OK: u16 = 0xcafe;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct RxAddresses {
    pub(super) free: u64,
    pub(super) used: u64,
    pub(super) status: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Alive {
    pub(super) flags: u16,
    pub(super) lmac_major: u32,
    pub(super) lmac_minor: u32,
    pub(super) umac_major: u32,
    pub(super) umac_minor: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Packet {
    pub(super) opcode: u8,
    pub(super) group: u8,
    pub(super) sequence: u16,
    pub(super) payload_len: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ReceiveStep {
    Idle,
    Progress,
    Packet(Packet),
}


#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    InvalidDma,
    DescriptorsRefreshed,
    AlivePending,
    CommandsPublished,
    Producer(u16),
    Vid(u16),
    DuplicateVid(u16),
    Packet,
    PayloadBuffer(usize),
    AliveLength(usize),
    AliveStatus(u16),
}

/// One firmware receive queue over separate free and used descriptor rings.
pub(super) struct RxRing {
    virt: NonNull<u8>,
    phys: u64,
    free_write: u16,
    used_read: u16,
    observed_closed: u16,
    posted: [u64; BITMAP_WORDS],
    retired: [u64; BITMAP_WORDS],
    vid_generations: [u8; RING_ENTRIES],
    active: Option<usize>,
    offset: usize,
    alive_received: bool,
    descriptors_refreshed: bool,
    commands_published: bool,
}

impl RxRing {
    /// Prepare the queue and zero the status area before exposing its addresses.
    ///
    /// # Safety
    /// `virt` and `phys` must describe the same pinned, coherent DMA
    /// allocation of at least `len` bytes. The caller must have exclusive CPU
    /// access before publishing the context. Keep the allocation mapped and
    /// reserved through the queue's use and until verified device quiescence.
    pub(super) unsafe fn prepare(virt: *mut u8, phys: u64, len: usize) -> Result<Self, Error> {
        let virt = NonNull::new(virt).ok_or(Error::InvalidDma)?;
        if len < DMA_BYTES
            || (virt.as_ptr() as usize) % BUFFER_BYTES != 0
            || phys == 0
            || phys % BUFFER_BYTES as u64 != 0
            || (virt.as_ptr() as usize).checked_add(DMA_BYTES).is_none()
            || phys.checked_add(DMA_BYTES as u64).is_none()
        {
            return Err(Error::InvalidDma);
        }
        ptr::write_bytes(virt.as_ptr(), 0, DMA_BYTES);
        let mut posted = [0; BITMAP_WORDS];
        posted[0] = (1 << PUBLISH_INDEX) - 1;
        let ring = Self {
            virt,
            phys,
            free_write: PUBLISH_INDEX,
            used_read: 0,
            observed_closed: 0,
            posted,
            retired: [0; BITMAP_WORDS],
            vid_generations: [0; RING_ENTRIES],
            active: None,
            offset: 0,
            alive_received: false,
            descriptors_refreshed: false,
            commands_published: false,
        };
        ring.write_free_descriptors();
        Ok(ring)
    }

    pub(super) fn addresses(&self) -> RxAddresses {
        RxAddresses {
            free: self.phys,
            used: self.phys + USED_OFFSET as u64,
            status: self.phys + STATUS_OFFSET as u64,
        }
    }

    /// Install the free descriptors again after the RFH configures its queue.
    ///
    /// # Safety
    /// Call after the firmware signals RFH readiness and before publishing
    /// any producer index. The RFH now knows the queue addresses, but it must
    /// not yet own any of its descriptors.
    pub(super) unsafe fn refresh_descriptors(&mut self) -> Result<(), Error> {
        if self.descriptors_refreshed {
            return Err(Error::DescriptorsRefreshed);
        }
        self.write_free_descriptors();
        self.descriptors_refreshed = true;
        Ok(())
    }

    /// Free entries must be CPU owned. This does not alter status or used entries.
    unsafe fn write_free_descriptors(&self) {
        for slot in 0..RING_ENTRIES {
            self.write_free_descriptor(slot, slot, (slot + 1) as u16);
        }
        fence(Ordering::Release);
    }

    /// The host must own the free slot and the buffer during this write.
    unsafe fn write_free_descriptor(&self, free_slot: usize, buffer: usize, vid: u16) {
        let physical = self.phys + buffer_offset(buffer) as u64;
        let descriptor = self
            .virt
            .as_ptr()
            .add(free_slot * FREE_DESC_BYTES)
            .cast::<u64>();
        ptr::write_volatile(descriptor, (physical | u64::from(vid)).to_le());
    }

    /// Find ALIVE after the RFH has been configured and `PUBLISH_INDEX` written.
    pub(super) fn poll(&mut self) -> Result<Option<Alive>, Error> {
        if self.alive_received {
            return Ok(None);
        }
        let producer = self.closed_index()?;
        while let Some((packet, payload)) = self.peek_packet(producer)? {
            self.advance(packet);
            if packet.opcode == ALIVE_OPCODE && packet.group == LEGACY_GROUP {
                let result = if packet.payload_len == ALIVE_V6_BYTES {
                    self.read_alive(payload)
                } else {
                    Err(Error::AliveLength(packet.payload_len))
                };
                if result.is_ok() {
                    self.alive_received = true;
                } else {
                    self.retire_active();
                }
                return result.map(Some);
            }
        }
        Ok(None)
    }

    /// Allow the command-phase batch after ALIVE. Publish the returned
    /// index through the RFH write-index register before receiving responses.
    /// Keep eight free descriptor slots vacant to distinguish full and empty.
    pub(super) fn extend_for_commands(&mut self) -> Result<u16, Error> {
        if !self.alive_received {
            return Err(Error::AlivePending);
        }
        if self.commands_published {
            return Err(Error::CommandsPublished);
        }
        self.closed_index()?;
        for slot in usize::from(PUBLISH_INDEX)..usize::from(COMMAND_PUBLISH_INDEX) {
            let (word, bit) = bit_location(slot);
            self.posted[word] |= bit;
        }
        self.commands_published = true;
        self.free_write = COMMAND_PUBLISH_INDEX;
        Ok(self.free_write)
    }

    /// Post full groups of eight retired buffers and return the new producer.
    /// Publish a returned index to the RFH immediately, including index zero.
    #[cfg(test)]
    pub(super) fn restock(&mut self) -> Option<u16> {
        self.restock_bounded(COMMAND_PUBLISH_INDEX / PUBLISH_BATCH)
    }

    /// A worker step may publish only a bounded count of eight-buffer batches.
    pub(super) fn restock_bounded(&mut self, max_batches: u16) -> Option<u16> {
        if !self.commands_published || max_batches == 0 {
            return None;
        }
        let retired: u16 = self
            .retired
            .iter()
            .map(|word| word.count_ones() as u16)
            .sum();
        let available = COMMAND_PUBLISH_INDEX - ring_distance(self.used_read, self.free_write);
        let mut remaining = retired.min(available).min(max_batches.saturating_mul(PUBLISH_BATCH))
            & !(PUBLISH_BATCH - 1);
        if remaining == 0 {
            return None;
        }

        for word in 0..BITMAP_WORDS {
            while remaining != 0 && self.retired[word] != 0 {
                let shift = self.retired[word].trailing_zeros() as usize;
                let buffer = word * WORD_BITS + shift;
                let bit = 1 << shift;
                self.retired[word] &= !bit;
                // Change the 12-bit opaque VID so that a duplicate already
                // in the used backlog cannot claim a freshly posted page.
                self.vid_generations[buffer] =
                    (self.vid_generations[buffer] + 1) & VID_GENERATION_MASK;
                let vid = self.vid(buffer);
                unsafe {
                    // Preserve the zero end marker when the next write is shorter.
                    ptr::write_bytes(
                        self.virt.as_ptr().add(buffer_offset(buffer)),
                        0,
                        BUFFER_BYTES,
                    );
                    self.write_free_descriptor(usize::from(self.free_write), buffer, vid);
                }
                self.posted[word] |= bit;
                self.free_write = (self.free_write + 1) & RING_MASK;
                remaining -= 1;
            }
        }
        fence(Ordering::Release);
        Some(self.free_write)
    }

    /// Test the shared receive path without a worker-step descriptor budget.
    #[cfg(test)]
    pub(super) fn poll_packet(&mut self, payload: &mut [u8]) -> Result<Option<Packet>, Error> {
        match self.poll_packet_bounded(payload, usize::MAX)? {
            ReceiveStep::Packet(packet) => Ok(Some(packet)),
            ReceiveStep::Idle | ReceiveStep::Progress => Ok(None),
        }
    }

    /// One packet or bounded descriptor-only progress. An empty completed
    /// page never causes a busy ring to monopolize the persistent worker.
    pub(super) fn poll_packet_bounded(
        &mut self,
        payload: &mut [u8],
        mut budget: usize,
    ) -> Result<ReceiveStep, Error> {
        let producer = self.closed_index()?;
        let Some((packet, offset)) = self.peek_packet_budget(producer, &mut budget)? else {
            return Ok(if self.active.is_none() && self.used_read != producer {
                ReceiveStep::Progress
            } else {
                ReceiveStep::Idle
            });
        };
        let dest = payload
            .get_mut(..packet.payload_len)
            .ok_or(Error::PayloadBuffer(packet.payload_len))?;
        // The completed descriptor gives the host ownership of the buffer.
        for (i, byte) in dest.iter_mut().enumerate() {
            *byte = unsafe { ptr::read_volatile(self.virt.as_ptr().add(offset + i)) };
        }
        self.advance(packet);
        Ok(ReceiveStep::Packet(packet))
    }

    fn closed_index(&mut self) -> Result<u16, Error> {
        let raw = unsafe {
            u16::from_le(ptr::read_volatile(
                self.virt.as_ptr().add(STATUS_OFFSET).cast(),
            ))
        };
        let closed_rb = raw & VID_MASK as u16;
        // The transport reports a 12-bit counter into a 512-entry ring.
        let producer = closed_rb & RING_MASK;
        let completed = ring_distance(self.used_read, producer);
        if completed < ring_distance(self.used_read, self.observed_closed)
            || completed > ring_distance(self.used_read, self.free_write)
        {
            return Err(Error::Producer(closed_rb));
        }

        // Firmware advances the status after writing the used descriptor and
        // packet. Observe those DMA writes after sampling its closed-RB index.
        fence(Ordering::Acquire);
        self.observed_closed = producer;
        Ok(producer)
    }

    fn vid(&self, buffer: usize) -> u16 {
        (usize::from(self.vid_generations[buffer]) * RING_ENTRIES + buffer + 1) as u16
    }

    fn take_buffer(&mut self) -> Result<(), Error> {
        let desc = USED_OFFSET + usize::from(self.used_read) * USED_DESC_BYTES;
        let vid = (unsafe { self.read32(desc) } & VID_MASK) as u16;
        let buffer = usize::from(vid.wrapping_sub(1) & RING_MASK);
        let limit = if self.commands_published {
            COMMAND_PUBLISH_INDEX
        } else {
            PUBLISH_INDEX
        };
        if vid == 0 || buffer >= usize::from(limit) || vid != self.vid(buffer) {
            return Err(Error::Vid(vid));
        }
        let (word, bit) = bit_location(buffer);
        if self.posted[word] & bit == 0 {
            return Err(Error::DuplicateVid(vid));
        }
        self.posted[word] &= !bit;
        self.used_read = (self.used_read + 1) & RING_MASK;
        self.active = Some(buffer);
        self.offset = 0;
        Ok(())
    }

    fn retire_active(&mut self) {
        if let Some(buffer) = self.active.take() {
            let (word, bit) = bit_location(buffer);
            self.retired[word] |= bit;
        }
    }

    fn peek_packet(&mut self, producer: u16) -> Result<Option<(Packet, usize)>, Error> {
        let mut budget = usize::MAX;
        self.peek_packet_budget(producer, &mut budget)
    }

    fn peek_packet_budget(
        &mut self,
        producer: u16,
        budget: &mut usize,
    ) -> Result<Option<(Packet, usize)>, Error> {
        loop {
            if self.active.is_none() {
                if self.used_read == producer {
                    return Ok(None);
                }
                if *budget == 0 {
                    return Ok(None);
                }
                *budget -= 1;
                self.take_buffer()?;
            }
            let header = buffer_offset(self.active.expect("an RX buffer is active")) + self.offset;
            let length_flags = unsafe { self.read32(header) };
            let command = unsafe { self.read32(header + LENGTH_BYTES) };
            if length_flags == RX_END_MARKER || length_flags == 0 && command == 0 {
                self.retire_active();
                continue;
            }
            let bytes = (length_flags & RX_LENGTH_MASK) as usize + LENGTH_BYTES;
            if !(PACKET_HEADER_BYTES..=BUFFER_BYTES - self.offset).contains(&bytes)
                || length_flags & RX_QUEUE_MASK != 0
            {
                self.retire_active();
                return Err(Error::Packet);
            }
            let [opcode, group, sequence_lo, sequence_hi] = command.to_le_bytes();
            return Ok(Some((
                Packet {
                    opcode,
                    group,
                    sequence: u16::from_le_bytes([sequence_lo, sequence_hi]),
                    payload_len: bytes - PACKET_HEADER_BYTES,
                },
                header + PACKET_HEADER_BYTES,
            )));
        }
    }

    fn advance(&mut self, packet: Packet) {
        self.offset += (PACKET_HEADER_BYTES + packet.payload_len).next_multiple_of(PACKET_ALIGN);
        if self.offset == BUFFER_BYTES {
            self.retire_active();
        }
    }

    fn read_alive(&self, payload: usize) -> Result<Alive, Error> {
        const LMAC_OFFSET: usize = 4;
        const UMAC_OFFSET: usize = LMAC_OFFSET + 2 * 48;
        // All fields read here are within the already validated v6 payload.
        unsafe {
            let status_flags = self.read32(payload);
            let status = status_flags as u16;
            if status != ALIVE_OK {
                return Err(Error::AliveStatus(status));
            }
            Ok(Alive {
                flags: (status_flags >> 16) as u16,
                lmac_major: self.read32(payload + LMAC_OFFSET),
                lmac_minor: self.read32(payload + LMAC_OFFSET + 4),
                umac_major: self.read32(payload + UMAC_OFFSET),
                umac_minor: self.read32(payload + UMAC_OFFSET + 4),
            })
        }
    }

    /// The caller must keep the aligned offset within the DMA allocation.
    unsafe fn read32(&self, offset: usize) -> u32 {
        u32::from_le(ptr::read_volatile(self.virt.as_ptr().add(offset).cast()))
    }
}

fn buffer_offset(buffer: usize) -> usize {
    BUFFERS_OFFSET + buffer * BUFFER_BYTES
}

fn bit_location(buffer: usize) -> (usize, u64) {
    (buffer / WORD_BITS, 1 << (buffer % WORD_BITS))
}

fn ring_distance(from: u16, to: u16) -> u16 {
    to.wrapping_sub(from) & RING_MASK
}
