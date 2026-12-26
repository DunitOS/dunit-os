//! Allocation bitmap operations: one LSB-first bit per partition sector.

pub(super) fn bit_get(bitmap: &[u8], index: u64) -> bool {
    let byte = (index / 8) as usize;
    byte < bitmap.len() && (bitmap[byte] >> (index % 8)) & 1 == 1
}

#[cfg(target_arch = "x86_64")]
pub(super) fn mark_used(bitmap: &mut [u8], start: u64, len: u64) {
    update_range(bitmap, start, len, true);
}

#[cfg(target_arch = "x86_64")]
pub(super) fn mark_free(bitmap: &mut [u8], start: u64, len: u64) {
    update_range(bitmap, start, len, false);
}

#[cfg(target_arch = "x86_64")]
fn update_range(bitmap: &mut [u8], start: u64, len: u64, used: bool) {
    let update = |byte: &mut u8, mask| {
        if used {
            *byte |= mask;
        } else {
            *byte &= !mask;
        }
    };
    // A one-sector write or truncate needs only one masked byte update.
    if len == 1 {
        if let Some(byte) = bitmap.get_mut((start / 8) as usize) {
            update(byte, 1 << (start % 8));
        }
        return;
    }
    let end = start
        .saturating_add(len)
        .min((bitmap.len() as u64).saturating_mul(8));
    if start >= end {
        return;
    }

    let first = (start / 8) as usize;
    let last = ((end - 1) / 8) as usize;
    let first_mask = u8::MAX << (start % 8);
    let last_mask = u8::MAX >> (7 - (end - 1) % 8);
    if first == last {
        update(&mut bitmap[first], first_mask & last_mask);
    } else {
        update(&mut bitmap[first], first_mask);
        bitmap[first + 1..last].fill(if used { u8::MAX } else { 0 });
        update(&mut bitmap[last], last_mask);
    }
}

#[cfg(test)]
mod tests {
    use super::{mark_free, mark_used};

    #[test]
    fn bulk_updates_match_single_bit_oracle() {
        let initial = [0x95, 0x36, 0x00, 0xff, 0x5b];
        let bits = initial.len() as u64 * 8;
        for start in 0..=bits + 1 {
            for len in (0..=bits + 1).chain([u64::MAX]) {
                for used in [false, true] {
                    let mut expected = initial;
                    for bit in start..start.saturating_add(len).min(bits) {
                        let mask = 1 << (bit % 8);
                        let byte = &mut expected[(bit / 8) as usize];
                        *byte = if used { *byte | mask } else { *byte & !mask };
                    }
                    let mut actual = initial;
                    let mark = if used { mark_used } else { mark_free };
                    mark(&mut actual, start, len);
                    assert_eq!(actual, expected, "start={start} len={len} used={used}");
                }
            }
        }
        mark_used(&mut [], 0, u64::MAX);
        mark_free(&mut [], u64::MAX, u64::MAX);
    }
}
