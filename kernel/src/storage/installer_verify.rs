//! Complete sector-aligned read-back with fixed caller-provided scratch.
pub(crate) fn matches_blocks(
    first_lba: u64, block_size: usize, expected: &[u8], scratch: &mut [u8],
    mut read: impl FnMut(u64, &mut [u8]) -> Option<usize>,
) -> bool {
    if block_size == 0 || expected.is_empty() || scratch.is_empty()
        || expected.len() % block_size != 0 || scratch.len() % block_size != 0
    { return false; }
    let Ok(blocks) = u64::try_from(expected.len() / block_size) else { return false; };
    if first_lba.checked_add(blocks).is_none() { return false; }
    let mut lba = first_lba;
    for wanted in expected.chunks(scratch.len()) {
        let output = &mut scratch[..wanted.len()];
        // Reject stale bytes even if a driver incorrectly reports a complete read.
        for (byte, wanted) in output.iter_mut().zip(wanted) { *byte = !*wanted; }
        if read(lba, output) != Some(wanted.len()) || &*output != wanted { return false; }
        lba += (wanted.len() / block_size) as u64;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    const B: usize = 512;
    const START: u64 = 2048;
    fn load(disk: &[u8], lba: u64, out: &mut [u8]) -> Option<usize> {
        let at = usize::try_from(lba.checked_sub(START)?).ok()?.checked_mul(B)?;
        out.copy_from_slice(disk.get(at..at.checked_add(out.len())?)?);
        Some(out.len())
    }
    #[test]
    fn entire_payload_and_short_final_chunk_are_read_in_order() {
        let mut disk = [0; 5 * B];
        for (i, byte) in disk.iter_mut().enumerate() { *byte = (i % 251) as u8; }
        let mut scratch = [0; 2 * B];
        let mut reads = [(0, 0); 3];
        let mut count = 0;
        assert!(matches_blocks(START, B, &disk, &mut scratch, |lba, out| {
            reads[count] = (lba, out.len()); count += 1; load(&disk, lba, out)
        }));
        assert_eq!(count, 3);
        assert_eq!(reads, [(START, 2 * B), (START + 2, 2 * B), (START + 4, B)]);
    }
    #[test]
    fn rejects_corruption_after_first_sector_and_at_final_byte() {
        let expected = [0x5a; 5 * B];
        let mut scratch = [0; 2 * B];
        for at in [B + 17, expected.len() - 1] {
            let mut disk = expected;
            disk[at] ^= 0x80;
            assert_eq!(disk[..B], expected[..B]);
            assert!(!matches_blocks(START, B, &expected, &mut scratch,
                |lba, out| load(&disk, lba, out)));
        }
    }
    #[test]
    fn fails_short_error_and_unwritten_success() {
        let expected = [0; 2 * B];
        let mut scratch = [0; B];
        assert!(!matches_blocks(START, B, &expected, &mut scratch, |_, _| None));
        assert!(!matches_blocks(START, B, &expected, &mut scratch, |_, out| {
            out.fill(0); Some(out.len() - 1)
        }));
        assert!(!matches_blocks(START, B, &expected, &mut scratch, |_, out| Some(out.len())));
    }
    #[test]
    fn invalid_alignment_empty_and_lba_overflow_do_not_read() {
        let expected = [1; B];
        let mut scratch = [0; B];
        assert!(!matches_blocks(START, B, &expected[..B-1], &mut scratch,
            |_, _| panic!("unaligned read")));
        assert!(!matches_blocks(START, B, &expected, &mut scratch[..0],
            |_, _| panic!("empty scratch")));
        assert!(!matches_blocks(u64::MAX, B, &expected, &mut scratch,
            |_, _| panic!("overflow read")));
        assert!(!matches_blocks(START, 0, &expected, &mut scratch,
            |_, _| panic!("invalid sector size")));
    }
}
