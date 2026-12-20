//! Frozen v3 metadata publication. The backend lock serializes changes to
//! the slot image; no path may mutate it before the outstanding checkpoints
//! finish. These checkpoints order metadata, not in-place file contents.

use super::{wire::SuperBlock, BACKUP_SB, BLOCK_SIZE, PRIMARY_SB};
use crate::fs::vfs::Result;

enum Stage {
    Slot,
    SlotBarrier,
    First,
    FirstBarrier,
    Mirror,
    MirrorBarrier,
}

pub(super) struct FrozenPublication {
    pub(super) generation: u64,
    pub(super) active_slot: u32,
    first: u64,
    mirror: u64,
    header: [u8; BLOCK_SIZE],
    stage: Stage,
}

impl FrozenPublication {
    pub(super) fn new(sb: SuperBlock, previous: u64) -> Self {
        let first = alternate_header(previous);
        let mut header = [0; BLOCK_SIZE];
        sb.encode(&mut header);
        Self {
            generation: sb.generation,
            active_slot: sb.active_slot,
            first,
            mirror: previous,
            header,
            stage: Stage::Slot,
        }
    }

    pub(super) fn mirror(sb: SuperBlock, confirmed: u64, header: [u8; BLOCK_SIZE]) -> Self {
        Self {
            generation: sb.generation,
            active_slot: sb.active_slot,
            first: confirmed,
            mirror: alternate_header(confirmed),
            header,
            // The reopened bytes were validated by the loader, but this
            // object cannot inherit a prior live commit's barrier result.
            stage: Stage::FirstBarrier,
        }
    }

    pub(super) fn advance(
        &mut self,
        mut write_slot: impl FnMut(u32) -> Result<()>,
        mut write_header: impl FnMut(u64, &[u8; BLOCK_SIZE]) -> Result<()>,
        mut barrier: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        loop {
            self.stage = match self.stage {
                Stage::Slot => {
                    // File payload may already have reached the device; the
                    // first barrier below also covers those prior writes.
                    write_slot(self.active_slot)?;
                    Stage::SlotBarrier
                }
                Stage::SlotBarrier => {
                    barrier()?;
                    Stage::First
                }
                Stage::First => {
                    write_header(self.first, &self.header)?;
                    Stage::FirstBarrier
                }
                Stage::FirstBarrier => {
                    barrier()?;
                    Stage::Mirror
                }
                Stage::Mirror => {
                    write_header(self.mirror, &self.header)?;
                    Stage::MirrorBarrier
                }
                // Failed barriers may actually have persisted their whole
                // phase. Retry only the barrier with the same frozen bytes.
                Stage::MirrorBarrier => return barrier(),
            };
        }
    }
}

fn alternate_header(lba: u64) -> u64 {
    if lba == PRIMARY_SB { BACKUP_SB } else { PRIMARY_SB }
}
