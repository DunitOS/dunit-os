//! Private shared *child* PMM transaction service. Uses the real common
//! FramePool/SpinLock leaf through bounded weak lock admission, no global
//! allocator, shared heap or production scheduler.
use super::secondary_atomic::set_once;
use crate::pmm_pool::{PhysicalAddress, PhysicalMemoryManager};
use core::sync::atomic::{AtomicU64, Ordering};
const PAGE: usize = 4096;
const MAX_WAIT: u64 = 8_000_000;
const MAX_TRY: u64 = 2_000_000;
pub(super) const CONTROL_LOW: usize = 0x2d000;
pub(super) const DATA_HIGH: usize = 0xffff_8000_0008_0000;

#[repr(C, align(64))]
pub(super) struct ChildControl {
    pub(super) pool: PhysicalMemoryManager,
    pub(super) base: usize,
    pub(super) count: usize,
    pub(super) allocated: AtomicU64,
    pub(super) frames: AtomicU64,
    pub(super) exhausted: AtomicU64,
    pub(super) released: AtomicU64,
    pub(super) aborted: AtomicU64,
}
impl ChildControl {
    pub(super) fn new(base: usize, count: usize, bitmap: &'static mut [u8]) -> Self {
        Self {
            pool: PhysicalMemoryManager::new(base, count * PAGE, bitmap),
            base,
            count,
            allocated: AtomicU64::new(0),
            frames: AtomicU64::new(0),
            exhausted: AtomicU64::new(0),
            released: AtomicU64::new(0),
            aborted: AtomicU64::new(0),
        }
    }
}
#[inline(always)]
fn counter() -> u64 {
    let value;
    unsafe {
        core::arch::asm!("mrs {}, CNTVCT_EL0",out(reg)value,options(nomem,nostack,preserves_flags));
    }
    value
}
#[inline(always)]
fn alloc(pool: &PhysicalMemoryManager, start: u64, ticks: u64) -> Option<Option<PhysicalAddress>> {
    for _ in 0..MAX_TRY {
        if let Some(result) = pool.try_alloc_frame_weak() {
            return Some(result);
        }
        if counter().wrapping_sub(start) >= ticks {
            return None;
        }
        core::hint::spin_loop();
    }
    None
}
#[inline(always)]
fn free(pool: &PhysicalMemoryManager, frame: PhysicalAddress, ticks: u64) -> bool {
    // Cleanup has an independent real deadline: an expired rendezvous
    // must not itself make the release impossible under lock contention.
    let start = counter();
    for _ in 0..MAX_TRY {
        if let Some(result) = pool.try_free_frame_weak(frame) {
            return result;
        }
        if counter().wrapping_sub(start) >= ticks {
            return false;
        }
        core::hint::spin_loop();
    }
    false
}
#[inline(always)]
fn await_full(atom: &AtomicU64, full: u64, start: u64, ticks: u64) -> bool {
    for _ in 0..MAX_WAIT {
        let value = atom.load(Ordering::Acquire);
        if value == full {
            return true;
        }
        if value & !full != 0 || counter().wrapping_sub(start) >= ticks {
            return false;
        }
        core::hint::spin_loop();
    }
    false
}
#[inline(always)]
pub(super) fn sentinel(index: u64, physical: u64) -> u64 {
    0x8ac5a38fc0cadd71u64 ^ physical ^ index.rotate_left(32)
}
#[repr(C)]
pub(super) struct ChildResult {
    frame: u64,
    value: u64,
    oom: u64,
    pc: u64,
}

/// Internal AAPCS64 payload. AP owns fixed stack result; its control
/// address is identical in BSP/AP TTBR0 because the actual PMM holds a
/// bitmap slice pointer. Only one globally-parent-retained real frame
/// may be used, and only until actual common allocator release.
#[unsafe(no_mangle)]
#[unsafe(link_section = ".arm_secondary_compute")]
#[inline(never)]
pub(super) unsafe extern "C" fn green_tea_arm_secondary_child_pmm(
    control: *const ChildControl,
    index: u64,
    count: u64,
    ticks: u64,
    data_va: usize,
    out: *mut ChildResult,
) -> u64 {
    if !(2..=7).contains(&count) || index >= count || ticks == 0 || data_va == 0 {
        return 0;
    }
    let c = unsafe { &*control };
    if c.count != count as usize {
        return 0;
    }
    let start = counter();
    let bit = 1u64.wrapping_shl(index as u32);
    let full = 1u64.wrapping_shl(count as u32).wrapping_sub(1);
    let Some(Some(frame)) = alloc(&c.pool, start, ticks) else {
        return 0;
    };
    let frame_addr = frame.as_usize();
    let Some(offset) = frame_addr.checked_sub(c.base) else {
        return 0;
    };
    if offset % PAGE != 0 || offset / PAGE >= c.count {
        return 0;
    }
    // An impossible duplicate is not freed (it could belong to peer).
    if !set_once(&c.frames, 1u64.wrapping_shl((offset / PAGE) as u32), full) {
        return 0;
    }
    let Some(va) = data_va.checked_add(offset) else {
        return 0;
    };
    let expected = sentinel(index, frame_addr as u64);
    let value = unsafe {
        core::ptr::write_volatile(va as *mut u64, expected);
        let value = core::ptr::read_volatile(va as *const u64);
        // Only this allocated frame's sentinel line is owned/written.
        core::arch::asm!("dc cvac, {}","dsb sy",in(reg)va,options(nostack,preserves_flags));
        value
    };
    let mut valid = value == expected
        && set_once(&c.allocated, bit, full)
        && await_full(&c.allocated, full, start, ticks);
    if valid {
        // Every AP currently holds its unique real frame. OOM is only
        // Some(None) from the actual acquired allocator lock, not a
        // fabricated result or lock contention.
        valid = matches!(alloc(&c.pool, start, ticks), Some(None))
            && set_once(&c.exhausted, bit, full)
            && await_full(&c.exhausted, full, start, ticks);
    }
    // Known valid unique allocation can be released even on deadline
    // failure. A stuck/ambiguous lock is detected by BSP after OFF.
    let released = free(&c.pool, frame, ticks);
    if !released {
        return 0;
    }
    if !valid {
        // Actual release after incomplete held-frame rendezvous; no
        // successful PMM command is published on this negative path.
        let _ = set_once(&c.aborted, bit, full);
        return 0;
    }
    if !set_once(&c.released, bit, full) {
        return 0;
    }
    let pc: u64;
    unsafe {
        core::arch::asm!("adr {}, .",out(reg)pc,options(nomem,nostack,preserves_flags));
        core::ptr::write(
            out,
            ChildResult {
                frame: frame_addr as u64,
                value,
                oom: 1,
                pc,
            },
        );
    }
    1
}
