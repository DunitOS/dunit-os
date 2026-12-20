//! A dirty hint describes changes to the previously displayed full image.
type FrameKey = (u32, u32, u64);

pub(crate) fn can_apply(active: bool, previous: Option<FrameKey>, next: FrameKey) -> bool {
    // When the client replaces its shared buffer the backend may attach a
    // different (possibly blank) GPU resource, even for the same surface.
    // Send a full transfer until that backing becomes the last direct frame.
    active && matches!(previous, Some((pid, handle, _)) if (pid, handle) == (next.0, next.1))
}

type Dirty = (i32, i32, u32, u32);

/// Accumulate accepted buffer-local damage while the compositor pumps requests.
pub(crate) fn union(a: Dirty, b: Dirty) -> Dirty {
    let x = a.0.min(b.0);
    let y = a.1.min(b.1);
    let right = (i64::from(a.0) + i64::from(a.2)).max(i64::from(b.0) + i64::from(b.2));
    let bottom = (i64::from(a.1) + i64::from(a.3)).max(i64::from(b.1) + i64::from(b.3));
    (x, y, (right - i64::from(x)) as u32, (bottom - i64::from(y)) as u32)
}

/// None requests a complete transfer, not a compositor repaint.
pub(crate) fn transfer_rect(
    active: bool,
    previous: Option<FrameKey>,
    next: FrameKey,
    accumulated: Option<Dirty>,
    width: u32,
    height: u32,
) -> Option<[u32; 4]> {
    if !can_apply(active, previous, next) {
        return None;
    }
    // A pump may accept A → B → A before presenting. The final complete
    // image lives in A, but B contributed its own dirty region. Use the
    // accumulated bounds, not only the damage attached to the final commit.
    let (x, y, w, h) = accumulated?;
    let x = u32::try_from(x).ok()?;
    let y = u32::try_from(y).ok()?;
    if w == 0 || h == 0 || x.checked_add(w)? > width || y.checked_add(h)? > height {
        return None;
    }
    Some([x, y, w, h])
}

#[cfg(test)]
mod tests {
    use super::{can_apply, transfer_rect, union};

    #[test]
    fn stable_direct_backing_can_apply_later_commit_damage() {
        assert!(can_apply(true, Some((9, 17, 40)), (9, 17, 41)));
    }

    #[test]
    fn same_client_replacement_backing_requires_full_transfer() {
        assert!(!can_apply(true, Some((9, 17, 40)), (9, 18, 41)));
    }

    #[test]
    fn client_change_always_requires_full_transfer() {
        assert!(!can_apply(true, Some((9, 17, 40)), (10, 17, 41)));
    }

    #[test]
    fn fresh_or_inactive_direct_path_requires_full_transfer() {
        assert!(!can_apply(true, None, (9, 17, 41)));
        assert!(!can_apply(false, Some((9, 17, 40)), (9, 17, 41)));
    }

    #[test]
    fn returning_to_the_active_backing_transfers_both_batched_changes() {
        let a = (9, 17, 40);
        let b_edit = (1, 2, 2, 1);
        let a_edit = (8, 4, 2, 1);
        let mut final_image = [0u8; 12 * 6];
        final_image[2 * 12 + 1..2 * 12 + 3].fill(4);
        final_image[4 * 12 + 8..4 * 12 + 10].fill(9);
        let transfer = |[x, y, w, h]: [u32; 4]| {
            let mut shown = [0u8; 12 * 6];
            for row in y..y+h {
                let start = (row * 12 + x) as usize;
                shown[start..start + w as usize].copy_from_slice(&final_image[start..start + w as usize]);
            }
            shown
        };
        let latest = (9, 17, 42);
        let latest_only = transfer_rect(true, Some(a), latest, Some(a_edit), 12, 6).unwrap();
        assert_ne!(transfer(latest_only), final_image);
        let batched = transfer_rect(true, Some(a), latest, Some(union(b_edit, a_edit)), 12, 6).unwrap();
        assert_eq!(batched, [1, 2, 9, 3]);
        assert_eq!(transfer(batched), final_image);
    }

    #[test]
    fn unproven_or_out_of_bounds_dirty_extent_requires_full_transfer() {
        let a = (9, 17, 40);
        let next = (9, 17, 41);
        assert_eq!(transfer_rect(true, Some(a), next, None, 12, 6), None);
        for bad in [(-1, 0, 1, 1), (12, 0, 1, 1), (0, 0, 0, 2), (0, 5, 1, 2)] {
            assert_eq!(transfer_rect(true, Some(a), next, Some(bad), 12, 6), None);
        }
        assert_eq!(transfer_rect(true, Some(a), (9, 18, 41), Some((1, 1, 2, 2)), 12, 6), None);
        assert_eq!(transfer_rect(true, Some(a), next, Some((10, 4, 2, 2)), 12, 6), Some([10, 4, 2, 2]));
    }
}
