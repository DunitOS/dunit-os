//! Shared pure bounded mailbox challenge/validation, and optional isolated
//! AP no_std Rust service. No global mutable state, arbitrary pointer
//! command, allocator, scheduler, panic path, or general kernel text.
pub(super) const ROUNDS: u64 = 3;

#[inline(always)]
pub(super) fn command(cookie: u64, generation: u64) -> u64 {
    cookie.rotate_left(13) ^ generation.rotate_left(37)
}
#[inline(always)]
pub(super) fn response(cookie: u64, generation: u64) -> u64 {
    !command(cookie, generation).rotate_right(11) ^ cookie ^ generation.rotate_left(7)
}
#[inline(always)]
fn step_digest(cookie: u64, generation: u64, previous: u64) -> u64 {
    previous ^ response(cookie, generation) ^ command(cookie, generation).rotate_right(19)
}
pub(super) fn digest(cookie: u64, completed: u64) -> u64 {
    (1..=completed).fold(0, |previous, generation| {
        step_digest(cookie, generation, previous)
    })
}
#[cfg(any(test, feature = "arm-secondary-rust-service-probe"))]
#[inline(always)]
fn validate_and_reply(
    cookie: u64,
    completed: u64,
    generation: u64,
    payload: u64,
    previous_digest: u64,
) -> Option<(u64, u64)> {
    if generation == 0
        || generation > ROUNDS
        || completed.checked_add(1) != Some(generation)
        || payload != command(cookie, generation)
    {
        return None;
    }
    Some((
        response(cookie, generation),
        step_digest(cookie, generation, previous_digest),
    ))
}

#[cfg(feature = "arm-secondary-rust-service-probe")]
#[repr(C)]
pub(super) struct ComputeResult {
    reply: u64,
    digest: u64,
    pc: u64,
}

/// Internal AAPCS64 call from the AP-owned stack. The only output is a
/// fixed 24-byte result; the caller owns the pointer and keeps it private.
/// The optional image is inspected after link for external calls/relocs.
/// Actual executing PC is sampled inside the Rust callee.
#[cfg(feature = "arm-secondary-rust-service-probe")]
#[unsafe(no_mangle)]
#[unsafe(link_section = ".arm_secondary_compute")]
#[inline(never)]
pub(super) unsafe extern "C" fn green_tea_arm_secondary_compute(
    cookie: u64,
    completed: u64,
    generation: u64,
    payload: u64,
    previous_digest: u64,
    output: *mut ComputeResult,
) -> u64 {
    let Some((reply, digest)) =
        validate_and_reply(cookie, completed, generation, payload, previous_digest)
    else {
        return 0;
    };
    let pc: u64;
    unsafe {
        core::arch::asm!("adr {}, .",out(reg)pc,options(nomem,nostack,preserves_flags));
        core::ptr::write(output, ComputeResult { reply, digest, pc });
    }
    1
}

#[cfg(feature = "arm-secondary-rust-service-probe")]
pub(super) const COMPUTE_HIGH: usize = 0xffff_8000_0006_0000;
#[cfg(feature = "arm-secondary-rust-service-probe")]
#[derive(Clone, Copy)]
pub(super) struct ComputeImage {
    pub(super) phys: usize,
    pub(super) entry_offset: usize,
    #[cfg(feature = "arm-secondary-atomic-probe")]
    pub(super) atomic_offset: usize,
    #[cfg(feature = "arm-secondary-child-pmm-probe")]
    pub(super) child_offset: usize,
}
#[cfg(feature = "arm-secondary-rust-service-probe")]
extern "C" {
    static __arm_secondary_compute_start: u8;
    static __arm_secondary_compute_end: u8;
}
#[cfg(feature = "arm-secondary-rust-service-probe")]
pub(super) fn image() -> Option<ComputeImage> {
    use super::{translate, translated, Probe, PAGE_SIZE};
    let start = core::ptr::addr_of!(__arm_secondary_compute_start) as usize;
    let end = core::ptr::addr_of!(__arm_secondary_compute_end) as usize;
    let entry = green_tea_arm_secondary_compute as *const () as usize;
    if start % PAGE_SIZE != 0
        || !(start..end).contains(&entry)
        || end.checked_sub(start)? > PAGE_SIZE
    {
        return None;
    }
    let phys = translate(start, Probe::El1Read)?;
    if phys % PAGE_SIZE != 0
        || !translated(start, phys, PAGE_SIZE, Probe::El1Read)
        || translate(start, Probe::El1Write).is_some()
        || translate(start, Probe::El0Read).is_some()
    {
        return None;
    }
    #[cfg(feature = "arm-secondary-atomic-probe")]
    let atomic_offset = {
        let pointer = super::secondary_atomic::green_tea_arm_secondary_atomic as *const () as usize;
        if !(start..end).contains(&pointer) {
            return None;
        }
        pointer - start
    };
    #[cfg(feature = "arm-secondary-child-pmm-probe")]
    let child_offset = {
        let pointer =
            super::secondary_child_pmm::green_tea_arm_secondary_child_pmm as *const () as usize;
        if !(start..end).contains(&pointer) {
            return None;
        }
        pointer - start
    };
    Some(ComputeImage {
        phys,
        entry_offset: entry - start,
        #[cfg(feature = "arm-secondary-atomic-probe")]
        atomic_offset,
        #[cfg(feature = "arm-secondary-child-pmm-probe")]
        child_offset,
    })
}
#[cfg(feature = "arm-secondary-rust-service-probe")]
pub(super) fn validate_image(entries: &[&super::Entry]) -> Option<()> {
    let image = image()?;
    let end = image.phys.checked_add(super::PAGE_SIZE)?;
    entries
        .iter()
        .any(|e| {
            e.entry_type == super::EntryType::EXECUTABLE_AND_MODULES
                && e.base <= image.phys as u64
                && e.base
                    .checked_add(e.length)
                    .is_some_and(|last| last >= end as u64)
        })
        .then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_three_generations_match_bsp_spec() {
        for cookie in [0x44554e4954415001u64, 0x44554e4954415007] {
            let mut actual = 0;
            for generation in 1..=ROUNDS {
                let (reply, next) = validate_and_reply(
                    cookie,
                    generation - 1,
                    generation,
                    command(cookie, generation),
                    actual,
                )
                .unwrap();
                assert_eq!(reply, response(cookie, generation));
                actual = next;
            }
            assert_eq!(actual, digest(cookie, ROUNDS));
        }
    }
    #[test]
    fn duplicate_skipped_zero_and_overflow_rejected() {
        let c = 0x44554e4954415001;
        for (completed, generation) in [(1, 1), (0, 2), (0, 0), (3, 4), (u64::MAX, 1)] {
            assert_eq!(
                validate_and_reply(c, completed, generation, command(c, generation), 0),
                None
            );
        }
    }
    #[test]
    fn wrong_target_or_corrupt_command_rejected() {
        let c = 0x44554e4954415001;
        assert_eq!(validate_and_reply(c, 0, 1, command(c ^ 1, 1), 0), None);
        assert_eq!(validate_and_reply(c, 0, 1, command(c, 1) ^ 1, 0), None);
    }
}
