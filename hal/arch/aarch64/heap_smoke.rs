//! Native witness for the actual shared allocator, not a local mock heap.
use crate::{allocator::heap_stats, boot_frames::PAGE_SIZE, pmm_pool::PhysicalMemoryManager};
use alloc::{boxed::Box, vec::Vec};
use core::{fmt::Write, hint::black_box};

const LARGE: usize = 3 * 1024 * 1024 + 777;

fn patterned_vec(size: usize) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    data.try_reserve_exact(size).ok()?;
    data.resize(size, 0);
    for (i, b) in data.iter_mut().enumerate() {
        *b = ((i ^ (i >> 12)) & 255) as u8;
    }
    if !black_box(&data).iter().enumerate().all(|(i, b)| *b == ((i ^ (i >> 12)) & 255) as u8) {
        return None;
    }
    Some(data)
}

pub(super) fn run(pool: &PhysicalMemoryManager, uart: &mut impl Write) -> Option<()> {
    let before = heap_stats();
    let mut boxed = Box::new([0u64; 32]);
    for (i, v) in boxed.iter_mut().enumerate() { *v = 0xced0_0000_0000_0000 | i as u64; }
    let box_ok = black_box(&boxed).iter().enumerate().all(|(i, v)| *v == 0xced0_0000_0000_0000 | i as u64);
    let small = patterned_vec(4096 + 13)?;
    if !box_ok || small.len() != 4109 || heap_stats().used_bytes <= before.used_bytes {
        return None;
    }
    drop(boxed);
    drop(small);
    let before_growth = heap_stats();
    let frames_before = pool.available_memory();
    let data = patterned_vec(LARGE)?;
    let start = data.as_ptr() as usize;
    let after_growth = heap_stats();
    let frames_after = pool.available_memory();
    if after_growth.total_bytes <= before_growth.total_bytes || frames_after >= frames_before
        || after_growth.used_bytes < LARGE as u64 {
        return None;
    }
    drop(data);
    let after_drop = heap_stats();
    if after_drop.total_bytes != after_growth.total_bytes || after_drop.free_bytes <= after_growth.free_bytes {
        return None;
    }
    let again = patterned_vec(LARGE)?;
    if again.as_ptr() as usize != start || heap_stats().total_bytes != after_growth.total_bytes
        || pool.available_memory() != frames_after {
        return None;
    }
    drop(again);
    // A real PMM exhaustion request (not a Vec capacity-overflow shortcut):
    // larger than both the free pool and all currently owned heap backing.
    let oversized = frames_after.checked_add(after_growth.total_bytes as usize)?.checked_add(PAGE_SIZE)?;
    let mut fail = Vec::<u8>::new();
    if fail.try_reserve_exact(oversized).is_ok() || fail.capacity() != 0
        || pool.available_memory() != frames_after || heap_stats().total_bytes != after_growth.total_bytes {
        return None;
    }
    writeln!(uart, "[ARM-HEAP] shared allocator Box/Vec readback PASS").ok()?;
    writeln!(uart, "[ARM-HEAP] PMM growth {} -> {} bytes; free pool {} -> {} bytes", before_growth.total_bytes, after_growth.total_bytes, frames_before, frames_after).ok()?;
    writeln!(uart, "[ARM-HEAP] freed block reused; no extra PMM frames; OOM rollback PASS").ok()?;
    Some(())
}
