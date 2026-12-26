//! Architecture-neutral physical-frame allocator. The leaf lock protects
//! bitmap/accounting transactions; firmware ingestion and cache reclaim live
//! in each kernel boot/runtime owner, never this shared mechanism.
use super::boot_frames::{aligned_pages, PAGE_SIZE};
#[path = "shared_backing.rs"]
mod shared_backing;
pub(crate) use shared_backing::SharedBacking;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalAddress(pub usize);

impl PhysicalAddress {
    pub fn as_usize(&self) -> usize {
        self.0
    }

    pub fn from_usize(addr: usize) -> Self {
        Self(addr)
    }
}

/// A freshly allocated physical frame whose ownership has not yet been
/// transferred to a mapping. Both VMMs return it to the common pool if any
/// subsequent table/permission admission fails.
pub(crate) struct PendingMappingFrame<'a> {
    pool: &'a PhysicalMemoryManager,
    frame: Option<PhysicalAddress>,
}

impl<'a> PendingMappingFrame<'a> {
    /// Caller uniquely owns this allocated frame and has not published it.
    pub(crate) unsafe fn from_allocated(
        pool: &'a PhysicalMemoryManager,
        frame: PhysicalAddress,
    ) -> Self {
        Self {
            pool,
            frame: Some(frame),
        }
    }

    #[cfg(target_arch = "aarch64")]
    pub(crate) fn address(&self) -> PhysicalAddress {
        self.frame.expect("pending mapping frame")
    }

    /// Only call once the VM has accepted the frame's ownership.
    pub(crate) fn commit(mut self) -> PhysicalAddress {
        self.frame.take().expect("pending mapping frame")
    }
}

impl Drop for PendingMappingFrame<'_> {
    fn drop(&mut self) {
        if let Some(frame) = self.frame.take() {
            self.pool.free_frame(frame);
        }
    }
}

// Runtime lock order: heap / AddressSpace / device owner -> frame pool.
// The frame-pool lock is a leaf: never allocate heap, map pages, log, call a
// process callback or wait for another CPU while holding it. PIC handlers
// use preallocated storage, and the TLB NMI only touches its mailbox and CR3.
struct FramePool {
    bitmap: &'static mut [u8],
    usable_frames: usize,
    free_frames: usize,
    next_hint: usize,
}
impl FramePool {
    /// Actual common one-frame transaction under the existing leaf
    /// spinlock. Keep bitmap hint, tail exclusion and free accounting.
    /// Checked slice access also lets the private AP witness execute
    /// without a compiler-generated panic path into general kernel text.
    #[inline(always)]
    fn take_one(&mut self, total_frames: usize) -> Option<usize> {
        if self.free_frames == 0 || self.bitmap.is_empty() {
            return None;
        }
        let len = self.bitmap.len();
        let start = self.next_hint.min(len - 1);
        let byte_index = self
            .bitmap
            .get(start..)?
            .iter()
            .position(|b| *b != 0xff)
            .map(|off| start + off)
            .or_else(|| self.bitmap.get(..start)?.iter().position(|b| *b != 0xff))?;
        let byte = self.bitmap.get_mut(byte_index)?;
        let bit = (!*byte).trailing_zeros() as usize;
        let index = byte_index.checked_mul(8)?.checked_add(bit)?;
        if index >= total_frames {
            return None;
        }
        *byte |= 1u8.wrapping_shl(bit as u32);
        self.free_frames -= 1;
        self.next_hint = byte_index;
        Some(index)
    }

    /// The same actual one-frame release for ordinary free and the
    /// private bounded try-lock caller; invalid/double free is ignored.
    #[inline(always)]
    fn give_one(&mut self, index: usize) -> bool {
        let Some(byte) = self.bitmap.get_mut(index / 8) else {
            return false;
        };
        let mask = 1u8.wrapping_shl((index % 8) as u32);
        if *byte & mask == 0 {
            return false;
        }
        *byte &= !mask;
        self.free_frames += 1;
        self.next_hint = self.next_hint.min(index / 8);
        true
    }

    fn first_free_run(&self, count: usize, limit: usize) -> Option<usize> {
        let mut run = 0;
        for (index, &used) in self.bitmap[..limit.div_ceil(8)].iter().enumerate() {
            let start = index * 8;
            let width = (limit - start).min(8);
            match used {
                0xff => run = 0,
                0 => {
                    if run + width >= count {
                        return Some(start - run);
                    }
                    run += width;
                }
                _ => {
                    for bit in 0..width {
                        if used & (1 << bit) == 0 {
                            run += 1;
                            if run == count {
                                return Some(start + bit + 1 - count);
                            }
                        } else {
                            run = 0;
                        }
                    }
                }
            }
        }
        None
    }

    fn mark_free(&mut self, index: usize) -> bool {
        let mask = 1u8 << (index % 8);
        let byte = &mut self.bitmap[index / 8];
        if *byte & mask == 0 {
            return false;
        }
        *byte &= !mask;
        true
    }

    fn mark_run_free(&mut self, start: usize, end: usize) -> usize {
        let first_byte = start / 8;
        let last_byte = (end - 1) / 8;
        let mut released = 0;
        for (index, byte) in (first_byte..=last_byte).zip(&mut self.bitmap[first_byte..=last_byte])
        {
            let base = index * 8;
            let low = start.saturating_sub(base);
            let high = (end - base).min(8);
            let mask = (u8::MAX << low) & (u8::MAX >> (8 - high));
            released += (*byte & mask).count_ones() as usize;
            *byte &= !mask;
        }
        released
    }

    // The first-fit search already verified that every bit in this run is
    // clear under the same lock. Interior bytes can be reserved as a slice.
    fn mark_free_run_used(&mut self, start: usize, end: usize) {
        let first = start / 8;
        let last = (end - 1) / 8;
        let low_mask = u8::MAX << (start % 8);
        let high_mask = u8::MAX >> (7 - (end - 1) % 8);
        if first == last {
            self.bitmap[first] |= low_mask & high_mask;
        } else {
            self.bitmap[first] |= low_mask;
            self.bitmap[first + 1..last].fill(u8::MAX);
            self.bitmap[last] |= high_mask;
        }
    }

    fn mark_used(&mut self, index: usize) -> bool {
        let mask = 1u8 << (index % 8);
        let byte = &mut self.bitmap[index / 8];
        if *byte & mask != 0 {
            return false;
        }
        *byte |= mask;
        true
    }
}

pub struct PhysicalMemoryManager {
    pool: crate::sync::SpinLock<FramePool>,
    total_frames: usize,
    base_addr: usize,
}

impl PhysicalMemoryManager {
    pub fn new(memory_start: usize, memory_size: usize, bitmap: &'static mut [u8]) -> Self {
        let total_frames = memory_size / PAGE_SIZE;
        let bitmap_size = (total_frames + 7) / 8;
        assert_eq!(memory_start % PAGE_SIZE, 0, "unaligned physical pool");
        assert!(
            memory_start.checked_add(total_frames * PAGE_SIZE).is_some(),
            "physical pool overflow"
        );
        assert!(
            bitmap_size <= bitmap.len(),
            "physical pool bitmap too small"
        );
        let bitmap = &mut bitmap[..bitmap_size];
        bitmap.fill(0);
        // Tail bits never name frames and must not appear allocatable.
        if total_frames % 8 != 0 {
            bitmap[bitmap_size - 1] = !((1u16 << (total_frames % 8)) - 1) as u8;
        }
        Self {
            pool: crate::sync::SpinLock::new(FramePool {
                bitmap,
                usable_frames: total_frames,
                free_frames: total_frames,
                next_hint: 0,
            }),
            total_frames,
            base_addr: memory_start,
        }
    }

    pub(crate) fn reserve_all_frames(&self) {
        let mut pool = self.pool.lock();
        pool.bitmap.fill(0xff);
        pool.usable_frames = 0;
        pool.free_frames = 0;
        pool.next_hint = 0;
    }

    pub(crate) fn mark_range_used_in_pool(&self, phys_start: usize, frame_count: usize) {
        let Some(offset) = phys_start.checked_sub(self.base_addr) else {
            return;
        };
        let first = offset / PAGE_SIZE;
        let last = first.saturating_add(frame_count).min(self.total_frames);
        let mut pool = self.pool.lock();
        let mut newly_used = 0usize;
        for index in first..last {
            if pool.mark_used(index) {
                newly_used += 1;
            }
        }
        pool.usable_frames = pool.usable_frames.saturating_sub(newly_used);
        pool.free_frames = pool.free_frames.saturating_sub(newly_used);
    }

    /// Makes only complete pages inside a usable memory-map region allocatable.
    pub(crate) fn mark_region_free_in_pool(&self, base: u64, length: u64) -> usize {
        let Some((aligned_start, aligned_end)) = aligned_pages(base, length) else {
            return 0;
        };
        let pool_end = self.base_addr + self.total_frames * PAGE_SIZE;
        let start = aligned_start.max(self.base_addr);
        let end = aligned_end.min(pool_end);
        if start >= end {
            return 0;
        }
        let first = (start - self.base_addr) / PAGE_SIZE;
        let last = (end - self.base_addr) / PAGE_SIZE;
        let mut pool = self.pool.lock();
        let mut newly_free = 0;
        for index in first..last {
            if pool.mark_free(index) {
                newly_free += 1;
            }
        }
        pool.usable_frames += newly_free;
        pool.free_frames += newly_free;
        newly_free
    }

    pub fn alloc_frame(&self) -> Option<PhysicalAddress> {
        let mut pool = self.pool.lock();
        let index = pool.take_one(self.total_frames)?;
        Some(PhysicalAddress(self.base_addr + index * PAGE_SIZE))
    }

    /// Private child-pool only: outer None is real lock contention;
    /// inner None is actual allocator exhaustion while holding the lock.
    #[cfg(feature = "arm-secondary-child-pmm-probe")]
    #[inline(always)]
    pub(crate) fn try_alloc_frame_weak(&self) -> Option<Option<PhysicalAddress>> {
        let mut pool = self.pool.try_lock_weak()?;
        Some(
            pool.take_one(self.total_frames)
                .map(|index| PhysicalAddress(self.base_addr + index * PAGE_SIZE)),
        )
    }

    #[cfg(feature = "arm-secondary-child-pmm-probe")]
    #[inline(always)]
    pub(crate) fn try_free_frame_weak(&self, addr: PhysicalAddress) -> Option<bool> {
        let Some(offset) = addr.0.checked_sub(self.base_addr) else {
            return Some(false);
        };
        if offset % PAGE_SIZE != 0 || offset / PAGE_SIZE >= self.total_frames {
            return Some(false);
        }
        let mut pool = self.pool.try_lock_weak()?;
        Some(pool.give_one(offset / PAGE_SIZE))
    }

    /// No unbounded acquisition even during private BSP retirement.
    #[cfg(feature = "arm-secondary-child-pmm-probe")]
    #[inline(always)]
    pub(crate) fn try_stats_weak(&self) -> Option<(usize, usize)> {
        let pool = self.pool.try_lock_weak()?;
        Some((pool.usable_frames * PAGE_SIZE, pool.free_frames * PAGE_SIZE))
    }

    /// Allocates one frame strictly below `max_phys_end` (exclusive).
    pub fn alloc_frame_below(&self, max_phys_end: usize) -> Option<PhysicalAddress> {
        if max_phys_end <= self.base_addr {
            return None;
        }
        let limit_frames = ((max_phys_end - self.base_addr) / PAGE_SIZE).min(self.total_frames);
        if limit_frames == 0 {
            return None;
        }
        let limit_bytes = limit_frames.div_ceil(8);
        let mut pool = self.pool.lock();
        if pool.free_frames == 0 {
            return None;
        }
        for (byte_index, byte) in pool.bitmap[..limit_bytes].iter().enumerate() {
            if *byte != 0xff {
                let bit = (!*byte).trailing_zeros() as usize;
                let index = byte_index * 8 + bit;
                if index < limit_frames {
                    pool.bitmap[byte_index] |= 1 << bit;
                    pool.free_frames -= 1;
                    return Some(PhysicalAddress(self.base_addr + index * PAGE_SIZE));
                }
            }
        }
        None
    }

    /// First-fit contiguous run; scan and reservation form one transaction.
    pub fn alloc_contiguous(&self, count: usize) -> Option<PhysicalAddress> {
        self.alloc_contiguous_below(count, usize::MAX)
    }

    /// First-fit contiguous run whose physical end stays `<= max_phys_end`.
    pub fn alloc_contiguous_below(
        &self,
        count: usize,
        max_phys_end: usize,
    ) -> Option<PhysicalAddress> {
        if count == 0 || count > self.total_frames {
            return None;
        }
        if count == 1 && max_phys_end == usize::MAX {
            return self.alloc_frame();
        } // no lock held on this path
        if max_phys_end <= self.base_addr {
            return None;
        }
        let limit_frames = ((max_phys_end - self.base_addr) / PAGE_SIZE).min(self.total_frames);
        let mut pool = self.pool.lock();
        if count > pool.free_frames || count > limit_frames {
            return None;
        }
        let start = pool.first_free_run(count, limit_frames)?;
        pool.mark_free_run_used(start, start + count);
        pool.free_frames -= count;
        Some(PhysicalAddress(self.base_addr + start * PAGE_SIZE))
    }

    /// Caller owns this allocated frame and has already retired all users/TLBs.
    pub fn free_frame(&self, addr: PhysicalAddress) {
        let Some(offset) = addr.0.checked_sub(self.base_addr) else {
            return;
        };
        if offset % PAGE_SIZE != 0 {
            return;
        }
        let index = offset / PAGE_SIZE;
        if index >= self.total_frames {
            return;
        }
        let mut pool = self.pool.lock();
        pool.give_one(index);
    }

    /// Releases a contiguous run after its owner has retired all users/TLBs.
    pub(crate) fn free_contiguous(&self, addr: PhysicalAddress, count: usize) {
        let Some(offset) = addr.0.checked_sub(self.base_addr) else {
            return;
        };
        if count == 0 || offset % PAGE_SIZE != 0 {
            return;
        }
        let start = offset / PAGE_SIZE;
        let Some(end) = start
            .checked_add(count)
            .filter(|&end| end <= self.total_frames)
        else {
            return;
        };
        let mut pool = self.pool.lock();
        let released = pool.mark_run_free(start, end);
        if released != 0 {
            pool.free_frames += released;
            pool.next_hint = pool.next_hint.min(start / 8);
        }
    }

    pub fn available_memory(&self) -> usize {
        self.pool.lock().free_frames * PAGE_SIZE
    }

    pub fn total_memory(&self) -> usize {
        self.pool.lock().usable_frames * PAGE_SIZE
    }

    pub fn stats_bytes(&self) -> (u64, u64) {
        let pool = self.pool.lock();
        (
            (pool.usable_frames * PAGE_SIZE) as u64,
            (pool.free_frames * PAGE_SIZE) as u64,
        )
    }
}
