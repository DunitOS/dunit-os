//! Shared read-only physical page cache for VFS-backed mappings (`P2`).
//! Keyed by `(backend_ptr, file_id, page_index)` where `file_id` encodes both
//! stable file identity and mutation version so writes/truncates never serve
//! stale bytes while active mapped references hold their frames until unmap.

use crate::memory::pmm::{get_pmm, PhysicalAddress};
use crate::memory::vmm::phys_to_virt;
use crate::sync::IrqSafeSpinLock;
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
    cache_held: bool,
    map_refs: usize,
    stamp: u64,
}

struct PageCache {
    active: BTreeMap<CacheKey, PhysicalAddress>,
    frames: BTreeMap<usize, FrameEntry>,
    next_stamp: u64,
    hits: u64,
    misses: u64,
}

impl PageCache {
    const fn new() -> Self {
        Self {
            active: BTreeMap::new(),
            frames: BTreeMap::new(),
            next_stamp: 1,
            hits: 0,
            misses: 0,
        }
    }

    fn bump_stamp(&mut self) -> u64 {
        let s = self.next_stamp;
        self.next_stamp = self.next_stamp.wrapping_add(1).max(1);
        s
    }

    fn evict_one_unpinned(&mut self, to_free: &mut Vec<PhysicalAddress>) -> bool {
        let victim = self
            .frames
            .iter()
            .filter(|(_, e)| e.cache_held && e.map_refs == 0)
            .min_by_key(|(_, e)| e.stamp)
            .map(|(&addr, e)| (addr, e.active_key));
        let Some((addr, active_key)) = victim else {
            return false;
        };
        if let Some(key) = active_key {
            self.active.remove(&key);
        }
        self.frames.remove(&addr);
        to_free.push(PhysicalAddress(addr));
        true
    }
}

static PAGE_CACHE: IrqSafeSpinLock<PageCache> = IrqSafeSpinLock::new(PageCache::new());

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

/// Shrinks up to `target` unpinned (`cache_held && map_refs == 0`) cached frames
/// using stack storage only so PMM/allocator OOM paths never recurse into heap.
pub(crate) fn shrink_frames(target: usize) -> usize {
    const MAX_BATCH: usize = 64;
    let mut batch = [PhysicalAddress(0); MAX_BATCH];
    let mut count = 0usize;
    let limit = target.min(MAX_BATCH);
    if limit == 0 {
        return 0;
    }
    {
        let mut cache = PAGE_CACHE.lock();
        while count < limit {
            let victim = cache
                .frames
                .iter()
                .filter(|(_, e)| e.cache_held && e.map_refs == 0)
                .min_by_key(|(_, e)| e.stamp)
                .map(|(&addr, e)| (addr, e.active_key));
            let Some((addr, active_key)) = victim else {
                break;
            };
            if let Some(key) = active_key {
                cache.active.remove(&key);
            }
            cache.frames.remove(&addr);
            batch[count] = PhysicalAddress(addr);
            count += 1;
        }
    }
    if count > 0 {
        if let Some(pmm) = get_pmm() {
            for &frame in &batch[..count] {
                pmm.free_frame(frame);
            }
        }
    }
    count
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
            let stamp = cache.bump_stamp();
            if let Some(entry) = cache.frames.get_mut(&frame.as_usize()) {
                entry.map_refs += 1;
                entry.stamp = stamp;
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
            let stamp = cache.bump_stamp();
            if let Some(entry) = cache.frames.get_mut(&existing.as_usize()) {
                entry.map_refs += 1;
                entry.stamp = stamp;
                cache.hits += 1;
                to_free.push(frame);
                existing
            } else {
                // Unreachable invariant recovery: adopt fresh frame cleanly.
                let stamp = cache.bump_stamp();
                cache.active.insert(key, frame);
                cache.frames.insert(
                    frame.as_usize(),
                    FrameEntry {
                        active_key: Some(key),
                        cache_held: true,
                        map_refs: 1,
                        stamp,
                    },
                );
                cache.misses += 1;
                frame
            }
        } else {
            while cache.active.len() >= MAX_CACHED_PAGES {
                if !cache.evict_one_unpinned(&mut to_free) {
                    break;
                }
            }
            let stamp = cache.bump_stamp();
            cache.active.insert(key, frame);
            cache.frames.insert(
                frame.as_usize(),
                FrameEntry {
                    active_key: Some(key),
                    cache_held: true,
                    map_refs: 1,
                    stamp,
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
    let entry = cache.frames.get_mut(&frame.as_usize())?;
    entry.map_refs = entry.map_refs.checked_add(1)?;
    Some(FramePin(frame))
}

pub(crate) fn release_frame(frame: PhysicalAddress) {
    let freed = {
        let mut cache = PAGE_CACHE.lock();
        let addr = frame.as_usize();
        if let Some(entry) = cache.frames.get_mut(&addr) {
            entry.map_refs = entry.map_refs.saturating_sub(1);
            if entry.map_refs == 0 && !entry.cache_held {
                if let Some(key) = entry.active_key {
                    cache.active.remove(&key);
                }
                cache.frames.remove(&addr);
                Some(frame)
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some(f) = freed {
        if let Some(pmm) = get_pmm() {
            pmm.free_frame(f);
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
            if let Some(entry) = cache.frames.get_mut(&addr) {
                entry.cache_held = false;
                entry.active_key = None;
                if entry.map_refs == 0 {
                    cache.frames.remove(&addr);
                    to_free.push(frame);
                }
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
