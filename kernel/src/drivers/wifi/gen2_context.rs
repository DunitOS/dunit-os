//! AX200 and AX201 Qu/QuZ firmware self-load context v0.
//!
//! The wire layout follows Intel iwlwifi iwl-context-info.h. The caller owns
//! the coherent context, queue, and firmware buffers through device stop.

use super::firmware::{Gen2Image, GEN2_DRAM_ENTRIES, GEN2_SECTION_BYTES};

pub(super) const CONTEXT_BYTES: usize = 0x700;
pub(super) const RX_ENTRIES: usize = 512;
pub(super) const RX_BUFFER_BYTES: usize = 4096;
pub(super) const RX_FREE_BYTES: usize = RX_ENTRIES * 8;
pub(super) const RX_USED_BYTES: usize = RX_ENTRIES * 4;
pub(super) const RX_STATUS_BYTES: usize = 12;
pub(super) const COMMAND_ENTRIES: usize = 32;
pub(super) const COMMAND_BYTES: usize = COMMAND_ENTRIES * 256;

const DMA32_END: u64 = 1 << 32;
const QUEUE_ALIGNMENT: u64 = 256;
const STATUS_ALIGNMENT: u64 = 16;
const FIRMWARE_ALIGNMENT: u64 = 4096;
const DRAM_UMAC_OFFSET: usize = 0xc0;
const DRAM_LMAC_OFFSET: usize = 0x2c0;
const DRAM_VIRTUAL_OFFSET: usize = 0x4c0;
const CONTROL_LONG_TFD: u32 = 1 << 8;
const CONTROL_RX_4K: u32 = (RX_BUFFER_BYTES as u32 / 1024) << 9;
const CONTROL_RX_CYCLIC_SIZE: u32 = RX_ENTRIES.ilog2() << 4;
const COMMAND_CYCLIC_SIZE: u8 = (COMMAND_ENTRIES.ilog2() - 3) as u8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    ContextSize,
    HardwareRevision,
    DmaAddress,
    DmaOverlap,
    SectionSize,
    SectionCount,
}

pub(super) struct Queues {
    pub(super) free_rbd: u64,
    pub(super) used_rbd: u64,
    pub(super) rbd_status: u64,
    pub(super) command: u64,
}

#[derive(Clone, Copy)]
struct DmaBlock {
    start: u32,
    bytes: u32,
}

impl DmaBlock {
    const EMPTY: Self = Self { start: 0, bytes: 0 };

    fn new(start: u64, bytes: usize, alignment: u64) -> Result<Self, Error> {
        let end = start.checked_add(bytes as u64).ok_or(Error::DmaAddress)?;
        if start == 0 || start % alignment != 0 || end > DMA32_END {
            return Err(Error::DmaAddress);
        }
        Ok(Self {
            start: start as u32,
            bytes: bytes as u32,
        })
    }

    fn overlaps(self, other: Self) -> bool {
        let start = u64::from(self.start);
        let other_start = u64::from(other.start);
        start < other_start + u64::from(other.bytes) && other_start < start + u64::from(self.bytes)
    }
}

pub(super) struct DramMap {
    entries: [[DmaBlock; GEN2_DRAM_ENTRIES]; 3],
    counts: [usize; 3],
}

impl DramMap {
    pub(super) const fn new() -> Self {
        Self {
            entries: [[DmaBlock::EMPTY; GEN2_DRAM_ENTRIES]; 3],
            counts: [0; 3],
        }
    }

    /// Append a copied firmware section in its validated TLV order.
    pub(super) fn push(
        &mut self,
        image: Gen2Image,
        physical: u64,
        bytes: usize,
    ) -> Result<(), Error> {
        if !(1..=GEN2_SECTION_BYTES).contains(&bytes) {
            return Err(Error::SectionSize);
        }
        let index = image_index(image);
        if self.counts[index] == GEN2_DRAM_ENTRIES {
            return Err(Error::SectionCount);
        }
        let block = DmaBlock::new(physical, bytes, FIRMWARE_ALIGNMENT)?;
        if self.blocks().any(|existing| block.overlaps(existing)) {
            return Err(Error::DmaOverlap);
        }
        self.entries[index][self.counts[index]] = block;
        self.counts[index] += 1;
        Ok(())
    }

    fn blocks(&self) -> impl Iterator<Item = DmaBlock> + '_ {
        self.entries
            .iter()
            .zip(self.counts)
            .flat_map(|(slots, count)| slots[..count].iter().copied())
    }
}

fn image_index(image: Gen2Image) -> usize {
    match image {
        Gen2Image::Lmac => 0,
        Gen2Image::Umac => 1,
        Gen2Image::Virtual => 2,
    }
}

/// Encode the device-visible bytes without publishing the DMA allocation.
/// The caller must place the context itself in its own 4 KiB-aligned block.
pub(super) fn write(
    page: &mut [u8],
    raw_hw_revision: u32,
    queues: Queues,
    sections: &DramMap,
) -> Result<(), Error> {
    let context = page.get_mut(..CONTEXT_BYTES).ok_or(Error::ContextSize)?;
    let mac_id = raw_hw_revision as u16;
    if mac_id == 0 || mac_id == u16::MAX {
        return Err(Error::HardwareRevision);
    }
    let [lmac, umac, paged] = sections.counts;
    if lmac == 0 || umac == 0 || paged < 2 {
        return Err(Error::SectionCount);
    }

    let queues = [
        DmaBlock::new(queues.free_rbd, RX_FREE_BYTES, QUEUE_ALIGNMENT)?,
        DmaBlock::new(queues.used_rbd, RX_USED_BYTES, QUEUE_ALIGNMENT)?,
        DmaBlock::new(queues.rbd_status, RX_STATUS_BYTES, STATUS_ALIGNMENT)?,
        DmaBlock::new(queues.command, COMMAND_BYTES, QUEUE_ALIGNMENT)?,
    ];
    for (index, block) in queues.iter().copied().enumerate() {
        if queues[..index]
            .iter()
            .any(|&previous| block.overlaps(previous))
            || sections.blocks().any(|section| section.overlaps(block))
        {
            return Err(Error::DmaOverlap);
        }
    }

    context.fill(0);
    context[..2].copy_from_slice(&mac_id.to_le_bytes());
    context[4..6].copy_from_slice(&((CONTEXT_BYTES / 4) as u16).to_le_bytes());
    let flags = CONTROL_LONG_TFD | CONTROL_RX_4K | CONTROL_RX_CYCLIC_SIZE;
    context[8..12].copy_from_slice(&flags.to_le_bytes());

    for (block, offset) in queues.into_iter().zip([0x18, 0x20, 0x28, 0x30]) {
        put_address(context, offset, block);
    }
    context[0x38] = COMMAND_CYCLIC_SIZE;
    for (image, offset) in [
        (Gen2Image::Lmac, DRAM_LMAC_OFFSET),
        (Gen2Image::Umac, DRAM_UMAC_OFFSET),
        (Gen2Image::Virtual, DRAM_VIRTUAL_OFFSET),
    ] {
        let index = image_index(image);
        for (slot, &block) in sections.entries[index][..sections.counts[index]]
            .iter()
            .enumerate()
        {
            put_address(context, offset + slot * 8, block);
        }
    }
    Ok(())
}

fn put_address(context: &mut [u8], offset: usize, block: DmaBlock) {
    context[offset..offset + 8].copy_from_slice(&u64::from(block.start).to_le_bytes());
}
