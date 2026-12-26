//! Narrow ARM64 lower-EL data translation fault decoder. This does not
//! authorize access, allocate memory or invent a general exception policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FaultAccess {
    Read,
    Write,
}

/// The saved exception frame is trusted kernel input. Only a synchronous
/// AArch64 EL0t Data Abort with valid FAR, a translation fault and no
/// cache-maintenance or stage-1-table-walk fault may be demand resolved.
pub(super) fn lower_translation_fault(
    esr: u64,
    spsr: u64,
    far: u64,
) -> Option<(usize, FaultAccess)> {
    const DATA_ABORT_LOWER: u64 = 0x24;
    const AARCH64_IL: u64 = 1 << 25;
    const INVALID_FAR: u64 = 1 << 10;
    const EXTERNAL_ABORT: u64 = 1 << 9;
    const CACHE_MAINTENANCE: u64 = 1 << 8;
    const STAGE1_WALK: u64 = 1 << 7;
    const WRITE: u64 = 1 << 6;
    if spsr & 0x1f != 0
        || (esr >> 26) & 0x3f != DATA_ABORT_LOWER
        || esr & AARCH64_IL == 0
        || esr & (INVALID_FAR | EXTERNAL_ABORT | CACHE_MAINTENANCE | STAGE1_WALK) != 0
        || !(4..=7).contains(&(esr & 0x3f))
    {
        return None;
    }
    Some((
        usize::try_from(far).ok()?,
        if esr & WRITE == 0 {
            FaultAccess::Read
        } else {
            FaultAccess::Write
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    const READ: u64 = 0x9200_0007;
    #[test]
    fn exact_lower_data_translation_faults_only() {
        for fsc in 4..=7 {
            assert_eq!(
                lower_translation_fault((READ & !0x3f) | fsc, 0x340, 0x200001),
                Some((0x200001, FaultAccess::Read))
            );
            assert_eq!(
                lower_translation_fault((READ & !0x3f) | fsc | 0x40, 0x340, 0x200001),
                Some((0x200001, FaultAccess::Write))
            );
        }
        for bit in [7, 8, 9, 10] {
            assert_eq!(
                lower_translation_fault(READ | 1 << bit, 0x340, 0x200001),
                None
            );
        }
        for ec in [0x20, 0x21, 0x25, 0x15] {
            assert_eq!(
                lower_translation_fault((READ & !(0x3f << 26)) | (ec << 26), 0x340, 0x200001),
                None
            );
        }
        for fsc in [0, 3, 8, 0xc, 0xd, 0xf, 0x10, 0x21] {
            assert_eq!(
                lower_translation_fault((READ & !0x3f) | fsc, 0x340, 0x200001),
                None
            );
        }
        for spsr in [5, 0x10, 0x14] {
            assert_eq!(lower_translation_fault(READ, spsr, 0x200001), None);
        }
        assert!(lower_translation_fault(READ & !(1 << 25), 0x340, 0x200001).is_none());
    }
}
