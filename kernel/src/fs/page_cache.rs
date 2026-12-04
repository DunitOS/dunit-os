//! Shared read-only physical page cache for VFS-backed mappings (`P2`).
//! Keyed by `(backend_ptr, file_id, page_index)` where `file_id` encodes both
//! stable file identity and mutation version so writes/truncates never serve
//! stale bytes while active mapped references hold their frames until unmap.

use crate::memory::pmm::{get_pmm, PhysicalAddress};
use crate::memory::vmm::phys_to_virt;
use crate::sync::SpinLock;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

const PAGE_SIZE: usize = 4096;
const MAX_CACHED_PAGES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct CacheKey {
    pub backend_ptr: usize,
    pub file_id: u64,
    pub page_index: u64,
}

#[derive(Clone, Copy)]
struct FrameEntry {
    active_key: Option<CacheKey>,
    map_refs: usize,
    prev_unpinned: Option<usize>,
    next_unpinned: Option<usize>,
}

struct PageCache {
    active: BTreeMap<CacheKey, PhysicalAddress>,
    frames: BTreeMap<usize, FrameEntry>,
    // Only active frames with zero mapping references are on this list.
    oldest_unpinned: Option<usize>,
    newest_unpinned: Option<usize>,
    hits: u64,
    misses: u64,
}

impl PageCache {
    const fn new() -> Self {
        Self {
            active: BTreeMap::new(),
            frames: BTreeMap::new(),
            oldest_unpinned: None,
            newest_unpinned: None,
            hits: 0,
            misses: 0,
        }
    }

    fn unlink_unpinned(&mut self, addr: usize) {
        let entry = self.frames.get_mut(&addr).unwrap();
        let prev = entry.prev_unpinned.take();
        let next = entry.next_unpinned.take();
        if let Some(prev) = prev {
            self.frames.get_mut(&prev).unwrap().next_unpinned = next;
        } else {
            self.oldest_unpinned = next;
        }
        if let Some(next) = next {
            self.frames.get_mut(&next).unwrap().prev_unpinned = prev;
        } else {
            self.newest_unpinned = prev;
        }
    }

    fn append_unpinned(&mut self, addr: usize) {
        let previous = self.newest_unpinned.replace(addr);
        self.frames.get_mut(&addr).unwrap().prev_unpinned = previous;
        if let Some(previous) = previous {
            self.frames.get_mut(&previous).unwrap().next_unpinned = Some(addr);
        } else {
            self.oldest_unpinned = Some(addr);
        }
    }

    fn pin_existing(&mut self, addr: usize) -> bool {
        let Some(entry) = self.frames.get_mut(&addr) else {
            return false;
        };
        let Some(next_refs) = entry.map_refs.checked_add(1) else {
            return false;
        };
        let was_unpinned = entry.map_refs == 0 && entry.active_key.is_some();
        entry.map_refs = next_refs;
        if was_unpinned {
            self.unlink_unpinned(addr);
        }
        true
    }

    fn evict_one_unpinned(&mut self) -> Option<PhysicalAddress> {
        let addr = self.oldest_unpinned?;
        self.unlink_unpinned(addr);
        let entry = self.frames.remove(&addr).unwrap();
        self.active.remove(&entry.active_key.unwrap());
        Some(PhysicalAddress(addr))
    }
}

static PAGE_CACHE: SpinLock<PageCache> = SpinLock::new(PageCache::new());

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CacheStats {
    pub cached_pages: usize,
    pub shared_refs: usize,
    pub hits: u64,
    pub misses: u64,
}

#[allow(dead_code)]
pub(crate) fn stats() -> CacheStats {
    let guard = PAGE_CACHE.lock();
    let shared_refs = guard.frames.values().map(|e| e.map_refs).sum();
    CacheStats {
        cached_pages: guard.active.len(),
        shared_refs,
        hits: guard.hits,
        misses: guard.misses,
    }
}

pub(crate) enum ReclaimMode {
    Wait,
    Try,
}

/// Shrinks up to `target` unpinned cached frames without allocating scratch.
/// Each victim uses one cache lock scope. Return its frame to PMM after unlock.
pub(crate) fn shrink_frames(target: usize, mode: ReclaimMode) -> usize {
    const MAX_BATCH: usize = 64;
    let Some(pmm) = get_pmm() else {
        return 0;
    };
    let limit = target.min(MAX_BATCH);
    for count in 0..limit {
        let victim = match mode {
            ReclaimMode::Wait => PAGE_CACHE.lock().evict_one_unpinned(),
            ReclaimMode::Try => PAGE_CACHE.try_lock().and_then(|mut cache| cache.evict_one_unpinned()),
        };
        let Some(frame) = victim else {
            return count;
        };
        pmm.free_frame(frame);
    }
    limit
}

#[cfg(feature = "boot-smoke-tests")]
pub(crate) fn verify_heap_reclaim_with_busy_cache() {
    let pmm = get_pmm().expect("heap reclaim probe PMM");
    let count = pmm.available_memory() / PAGE_SIZE + 1;
    assert!(count <= pmm.total_memory() / PAGE_SIZE);
    let _cache = PAGE_CACHE.lock();
    assert!(pmm.alloc_contiguous_reclaim(count).is_none());
}

/// Look up a cached 4 KiB page or populate it using `fill` outside any cache lock.
/// The returned pin owns one reference until it is dropped or transferred to
/// an installed mapping.
pub(crate) fn get_or_populate(
    key: CacheKey,
    fill: impl FnOnce(&mut [u8; PAGE_SIZE]) -> Result<(), i64>,
) -> Result<FramePin, i64> {
    {
        let mut cache = PAGE_CACHE.lock();
        if let Some(&frame) = cache.active.get(&key) {
            if cache.pin_existing(frame.as_usize()) {
                cache.hits += 1;
                return Ok(FramePin(frame));
            }
        }
    }

    let mut page_bytes = [0u8; PAGE_SIZE];
    fill(&mut page_bytes)?;

    let pmm = get_pmm().ok_or(-12)?; // ENOMEM
    let frame = pmm.alloc_frame_reclaim().ok_or(-12)?;
    unsafe {
        core::ptr::copy_nonoverlapping(
            page_bytes.as_ptr(),
            phys_to_virt(frame.as_usize()) as *mut u8,
            PAGE_SIZE,
        );
    }

    let mut to_free = Vec::new();
    let result = {
        let mut cache = PAGE_CACHE.lock();
        if let Some(&existing) = cache.active.get(&key) {
            if cache.pin_existing(existing.as_usize()) {
                cache.hits += 1;
                to_free.push(frame);
                existing
            } else {
                // Unreachable invariant recovery: adopt fresh frame cleanly.
                cache.active.insert(key, frame);
                cache.frames.insert(
                    frame.as_usize(),
                    FrameEntry {
                        active_key: Some(key),
                        map_refs: 1,
                        prev_unpinned: None,
                        next_unpinned: None,
                    },
                );
                cache.misses += 1;
                frame
            }
        } else {
            while cache.active.len() >= MAX_CACHED_PAGES {
                let Some(victim) = cache.evict_one_unpinned() else {
                    break;
                };
                to_free.push(victim);
            }
            cache.active.insert(key, frame);
            cache.frames.insert(
                frame.as_usize(),
                FrameEntry {
                    active_key: Some(key),
                    map_refs: 1,
                    prev_unpinned: None,
                    next_unpinned: None,
                },
            );
            cache.misses += 1;
            frame
        }
    };

    if !to_free.is_empty() {
        if let Some(pmm) = get_pmm() {
            for f in to_free {
                pmm.free_frame(f);
            }
        }
    }
    Ok(FramePin(result))
}

pub(crate) struct FramePin(PhysicalAddress);

impl FramePin {
    pub(crate) fn address(&self) -> PhysicalAddress {
        self.0
    }

    /// The mapping owner must call `release_frame` after detaching the page.
    pub(crate) fn into_mapping(self) -> PhysicalAddress {
        let frame = self.0;
        core::mem::forget(self);
        frame
    }
}

impl Drop for FramePin {
    fn drop(&mut self) {
        release_frame(self.0);
    }
}

/// Pin an existing cache frame while the caller still holds a reference to it.
pub(crate) fn pin_frame(frame: PhysicalAddress) -> Option<FramePin> {
    let mut cache = PAGE_CACHE.lock();
    cache.pin_existing(frame.as_usize()).then(|| FramePin(frame))
}

pub(crate) fn release_frame(frame: PhysicalAddress) {
    let freed = {
        let mut cache = PAGE_CACHE.lock();
        let addr = frame.as_usize();
        let Some(entry) = cache.frames.get_mut(&addr) else {
            return;
        };
        debug_assert_ne!(entry.map_refs, 0, "releasing an unpinned cache frame");
        if entry.map_refs == 0 {
            return;
        }
        entry.map_refs -= 1;
        if entry.map_refs != 0 {
            false
        } else if entry.active_key.is_some() {
            cache.append_unpinned(addr);
            false
        } else {
            cache.frames.remove(&addr);
            true
        }
    };
    if freed {
        if let Some(pmm) = get_pmm() {
            pmm.free_frame(frame);
        }
    }
}

pub(crate) fn invalidate_file(backend_ptr: usize, file_id: u64) {
    let start = CacheKey {
        backend_ptr,
        file_id,
        page_index: 0,
    };
    let end = CacheKey {
        backend_ptr,
        file_id,
        page_index: u64::MAX,
    };
    let mut to_free = Vec::new();
    {
        let mut cache = PAGE_CACHE.lock();
        let keys: Vec<(CacheKey, PhysicalAddress)> = cache
            .active
            .range(start..=end)
            .map(|(k, v)| (*k, *v))
            .collect();
        for (key, frame) in keys {
            cache.active.remove(&key);
            let addr = frame.as_usize();
            let entry = cache.frames.get_mut(&addr).unwrap();
            entry.active_key = None;
            if entry.map_refs == 0 {
                cache.unlink_unpinned(addr);
                cache.frames.remove(&addr);
                to_free.push(frame);
            }
        }
    }
    if !to_free.is_empty() {
        if let Some(pmm) = get_pmm() {
            for f in to_free {
                pmm.free_frame(f);
            }
        }
    }
}
