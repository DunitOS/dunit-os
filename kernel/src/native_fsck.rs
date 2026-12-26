//! Shared existing native recovery report wire boundary, with an authorized
//! checker supplied by the caller. No ambient block-device selection here.
use crate::{
    fs::dunitfs::{DunitFsError, FsckReport},
    native_call::numbers::{EIO, ENOMEM},
};
pub(crate) const FSCK_REPORT_BYTES: usize = 56;

pub(crate) fn checker_errno(error: DunitFsError) -> i64 {
    match error {
        DunitFsError::OutOfMemory => ENOMEM,
        _ => EIO,
    }
}

pub(crate) fn report_bytes(report: FsckReport) -> [u8; FSCK_REPORT_BYTES] {
    // Native #[repr(C)] u32/u64 wire offsets are unchanged. Explicitly zero
    // both alignment-padding regions, never copy an uninitialized struct.
    let mut bytes = [0; FSCK_REPORT_BYTES];
    for (offset, field) in [
        (0, report.primary_ok as u32),
        (4, report.backup_ok as u32),
        (8, report.slot_crc_ok as u32),
        (24, report.nodes_total),
        (28, report.nodes_ok),
        (32, report.nodes_corrupt),
        (36, report.duplicate_paths),
        (40, report.extent_errors),
        (44, report.bitmap_errors),
        (48, report.verdict.code()),
    ] {
        bytes[offset..offset+4].copy_from_slice(&field.to_le_bytes());
    }
    bytes[16..24].copy_from_slice(&report.generation.to_le_bytes());
    bytes
}

#[derive(Clone, Copy)]
pub(crate) struct FsckRequest(u64);

impl FsckRequest {
    /// Preserve mapping preflight ahead of partition selection/scanning.
    pub(crate) fn validate(
        address: u64,
        validate_write_mapping: impl FnOnce(u64, usize) -> Result<(), i64>,
    ) -> Result<Self, i64> {
        validate_write_mapping(address, FSCK_REPORT_BYTES)?;
        Ok(Self(address))
    }

    /// The caller retains its actual partition authority and output mapping.
    /// The result is successful only after checked complete report delivery.
    pub(crate) fn report(
        self,
        check: impl FnOnce() -> Result<FsckReport, i64>,
        copy_to_user: impl FnOnce(u64, &[u8]) -> Result<(), i64>,
    ) -> Result<FsckReport, i64> {
        let report = check()?;
        copy_to_user(self.0, &report_bytes(report))?;
        Ok(report)
    }
}
