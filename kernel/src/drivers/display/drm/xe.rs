// SPDX-License-Identifier: MIT
// Copyright © 2021, 2023 Intel Corporation
// Adapted from Linux v6.12 xe/xe_pci.c and xe/regs/xe_gt_regs.h.
// Only the graphics GT is in scope. The media GT uses a separate aperture.
pub(super) const GMD_ID: usize = 0xd8c;

pub(super) fn integrated_gmdid(model: &str, bdf: [u8; 3]) -> bool {
    // Limit this optional register probe to primary integrated graphics.
    // Discrete GPUs and secondary functions need separate qualification.
    bdf == [0, 2, 0] && matches!(model, "MTL" | "ARL_U" | "ARL_H" | "ARL_S" | "LNL")
}

pub(super) fn graphics_ip(value: u32) -> Option<(&'static str, u32, u32, u32)> {
    let arch = value >> 22;
    let release = (value >> 14) & 0xff;
    let revision = value & 0x3f;
    let name = match (arch, release) {
        (12, 70 | 71 | 74) => "Xe_LPG",
        (20, 1 | 4) => "Xe2",
        _ => return None,
    };
    Some((name, arch, release, revision))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_integrated_new_generations_have_an_enabled_probe() {
        assert_eq!(GMD_ID, 0xd8c);
        assert!(integrated_gmdid("MTL", [0, 2, 0]));
        assert!(integrated_gmdid("LNL", [0, 2, 0]));
        assert!(!integrated_gmdid("DG2_G10", [0, 2, 0]));
        assert!(!integrated_gmdid("MTL", [0, 2, 1]));
        assert!(!integrated_gmdid("BMG", [1, 0, 0]));
    }

    #[test]
    fn gmdid_matches_exact_architecture_and_release() {
        for (arch, release, name) in [(12, 70, "Xe_LPG"), (12, 71, "Xe_LPG"),
            (12, 74, "Xe_LPG"), (20, 1, "Xe2"), (20, 4, "Xe2")] {
            let value = (arch << 22) | (release << 14) | 0x1ac7;
            assert_eq!(graphics_ip(value), Some((name, arch, release, 7)));
        }
        for word in [0, u32::MAX, (12 << 22) | (72 << 14), (11 << 22) | (170 << 14)] {
            assert_eq!(graphics_ip(word), None);
        }
    }
}
