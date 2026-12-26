//! Private resource-observation witness using actual shared PMM/heap/root
//! counters. It does not publish an incomplete SystemStats syscall.
use crate::{
    fs::vfs,
    native_system_stats::ResourceFacts,
    pmm_pool::PhysicalMemoryManager,
};
use alloc::vec::Vec;
use core::{fmt::Write, hint::black_box};

fn sample(pool: &PhysicalMemoryManager) -> ResourceFacts {
    ResourceFacts::sample(pool.stats_bytes())
}
fn consistent(s: ResourceFacts) -> bool {
    s.pmm_free <= s.pmm_total && s.pmm_used().checked_add(s.pmm_free) == Some(s.pmm_total)
        && s.heap.used_bytes.checked_add(s.heap.free_bytes) == Some(s.heap.total_bytes)
        && s.uptime_hz != 0
}

pub(super) fn run(pool: &PhysicalMemoryManager, uart: &mut impl Write) -> Option<()> {
    let before = sample(pool);
    if !consistent(before) || before.pmm_total == 0 || before.heap.total_bytes == 0 {
        return None;
    }
    // Observe and retire an actual frame. No allocation between observations.
    let frame = pool.alloc_frame()?;
    let allocated = sample(pool);
    pool.free_frame(frame);
    let restored = sample(pool);
    let page = crate::boot_frames::PAGE_SIZE as u64;
    if !consistent(allocated) || !consistent(restored)
        || allocated.pmm_total != before.pmm_total
        || allocated.pmm_free.checked_add(page) != Some(before.pmm_free)
        || before.pmm_used().checked_add(page) != Some(allocated.pmm_used())
        || restored.pmm_free != before.pmm_free
    {
        return None;
    }
    // The common heap is actually live. Committed growth may stay with it;
    // check owned bytes increase and decrease rather than claiming shrink.
    let mut bytes = Vec::<u8>::new();
    bytes.try_reserve_exact(8192).ok()?;
    bytes.resize(8192, 0x7d);
    let with_heap = sample(pool);
    if !black_box(&bytes).iter().all(|b| *b == 0x7d) { return None; }
    drop(bytes);
    let after_heap = sample(pool);
    if !consistent(with_heap) || !consistent(after_heap)
        || with_heap.heap.used_bytes < restored.heap.used_bytes.checked_add(8192)?
        || after_heap.heap.used_bytes != restored.heap.used_bytes
    {
        return None;
    }

    // The real published root, not an unmounted capture filesystem.
    let archive = crate::initrd::get_initrd()?;
    let payload = archive.entries().iter().try_fold(0u64, |sum, entry| {
        sum.checked_add(entry.data.len() as u64)
    })?;
    if restored.root.files != archive.entries().len() as u64 || restored.root.bytes != payload {
        return None;
    }
    let entry = archive.entries().first()?;
    let file = vfs::open_kernel_file("/", &entry.name).ok()?;
    let open = sample(pool);
    let mut one = [0; 1];
    let expected = entry.data.first().copied();
    let read = file.read(&mut one).ok()?;
    drop(file);
    let closed = sample(pool);
    if open.root.open_handles != restored.root.open_handles.checked_add(1)?
        || closed.root.open_handles != restored.root.open_handles
        || open.root.files != restored.root.files || closed.root.bytes != payload
        || read != usize::from(expected.is_some())
        || (read == 1 && Some(one[0]) != expected)
    {
        return None;
    }

    // Compatibility uptime is derived from the actual moving CNTVCT clock
    // using the same clock boundary as x86. No fabricated tick interrupts.
    let deadline = crate::clock::Deadline::after_ms(20);
    for _ in 0..5_000_000 {
        if deadline.expired() { break; }
        crate::arch::local_irq::relax();
    }
    let after = sample(pool);
    if !deadline.expired() || after.uptime_ticks <= before.uptime_ticks
        || after.uptime_hz != crate::clock::TICKS_PER_SECOND {
        return None;
    }
    writeln!(uart, "[ARM-SYSTEM-FACTS] actual PMM frame delta={} reclaimed; heap owned bytes {} -> {} -> {}; root files={} bytes={} handles {} -> {} -> {}; clock ticks {} -> {} hz={}; no complete Process/IPC/NIC report",
        page, restored.heap.used_bytes, with_heap.heap.used_bytes, after_heap.heap.used_bytes,
        restored.root.files, restored.root.bytes, restored.root.open_handles, open.root.open_handles,
        closed.root.open_handles, before.uptime_ticks, after.uptime_ticks, after.uptime_hz).ok()
}
