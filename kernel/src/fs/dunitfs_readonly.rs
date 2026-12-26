//! Private read-only DunitFS recovery over an immutable explicitly admitted
//! partition snapshot; not a block-device registration or mounted Data FS.
include!("dunitfs_format.rs");

pub(crate) fn check_partition_snapshot(image: &[u8]) -> core::result::Result<FsckReport, DunitFsError> {
    // The feature-gated Limine module extent has already been checked; a
    // malformed partial sector cannot be interpreted as a full volume.
    if image.len() % BLOCK_SIZE != 0 {
        return Err(DunitFsError::InvalidBlockSize);
    }
    let blocks = (image.len() / BLOCK_SIZE) as u64;
    recovery::check_generations(blocks, &mut alloc::vec::Vec::new(), &mut |relative, bytes| {
        if bytes.is_empty() || bytes.len() % BLOCK_SIZE != 0 {
            return Err(DunitFsError::Io);
        }
        let start = usize::try_from(relative).ok()
            .and_then(|sector| sector.checked_mul(BLOCK_SIZE)).ok_or(DunitFsError::Io)?;
        let end = start.checked_add(bytes.len()).ok_or(DunitFsError::Io)?;
        bytes.copy_from_slice(image.get(start..end).ok_or(DunitFsError::Io)?);
        Ok(())
    })
}
