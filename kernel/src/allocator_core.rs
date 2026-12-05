//! Coalescing free list and bounded size-class magazines for the kernel heap.

use core::alloc::Layout;
use core::ptr;

pub(crate) const NUM_CLASSES: usize = 7;
pub(crate) const CLASS_BLOCK_SIZES: [usize; NUM_CLASSES] = [32, 64, 128, 256, 512, 1024, 2048];
const HEADER_SIZE: usize = core::mem::size_of::<AllocationHeader>();
// Small alignment gaps cost more free-list traversal than they return in space.
const MIN_REUSABLE_ALIGNMENT_PREFIX: usize = 1024;
const SLAB_TAG: usize = 1usize << (usize::BITS - 1);
const CLASS_INDEX_MASK: usize = 0x7;

const REFILL_BATCH: [usize; NUM_CLASSES] = [32, 32, 16, 16, 8, 4, 2];
const MAG_CAP: [usize; NUM_CLASSES] = [64, 64, 32, 32, 16, 8, 4];

#[repr(C, align(16))]
pub(crate) struct FreeBlock {
    pub(crate) size: usize,
    pub(crate) next: *mut FreeBlock,
}

#[repr(C)]
pub(crate) struct AllocationHeader {
    pub(crate) block_start: usize,
    pub(crate) block_size: usize,
}

#[repr(C)]
pub(crate) struct SlabNode {
    pub(crate) next: *mut SlabNode,
}

#[inline]
pub(crate) fn size_class_for(layout: Layout) -> Option<usize> {
    if layout.align() > 16 {
        return None;
    }
    let payload = layout.size().max(1);
    let total = payload.checked_add(HEADER_SIZE)?;
    if total > CLASS_BLOCK_SIZES[NUM_CLASSES - 1] {
        return None;
    }
    let mut idx = 0;
    while idx < NUM_CLASSES {
        if total <= CLASS_BLOCK_SIZES[idx] {
            return Some(idx);
        }
        idx += 1;
    }
    None
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct KernelHeapStats {
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub used_bytes: u64,
    pub free_blocks: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AllocatorTelemetry {
    pub fast_allocs: u64,
    pub fast_frees: u64,
    pub global_allocs: u64,
    pub global_frees: u64,
    pub refills: u64,
    pub flushes: u64,
}

impl AllocatorTelemetry {
    pub(crate) const fn new() -> Self {
        Self {
            fast_allocs: 0,
            fast_frees: 0,
            global_allocs: 0,
            global_frees: 0,
            refills: 0,
            flushes: 0,
        }
    }

    pub(crate) fn add(&mut self, other: Self) {
        self.fast_allocs += other.fast_allocs;
        self.fast_frees += other.fast_frees;
        self.global_allocs += other.global_allocs;
        self.global_frees += other.global_frees;
        self.refills += other.refills;
        self.flushes += other.flushes;
    }
}

pub(crate) struct SlabBin {
    head: usize,
    count: usize,
}

impl SlabBin {
    pub(crate) const fn new() -> Self {
        Self { head: 0, count: 0 }
    }

    #[inline]
    pub(crate) unsafe fn push(&mut self, node: *mut SlabNode) {
        (*node).next = self.head as *mut SlabNode;
        self.head = node as usize;
        self.count += 1;
    }

    #[inline]
    pub(crate) unsafe fn pop(&mut self) -> *mut SlabNode {
        if self.head == 0 {
            return ptr::null_mut();
        }
        let node = self.head as *mut SlabNode;
        self.head = (*node).next as usize;
        self.count -= 1;
        node
    }
}

pub(crate) struct CpuCache {
    bins: [SlabBin; NUM_CLASSES],
    pub(crate) free_bytes: usize,
    pub(crate) telemetry: AllocatorTelemetry,
}

impl CpuCache {
    pub(crate) const fn new() -> Self {
        Self {
            bins: [const { SlabBin::new() }; NUM_CLASSES],
            free_bytes: 0,
            telemetry: AllocatorTelemetry::new(),
        }
    }

    #[inline]
    pub(crate) unsafe fn pop(&mut self, class_idx: usize) -> *mut SlabNode {
        let node = self.bins[class_idx].pop();
        if !node.is_null() {
            self.free_bytes -= CLASS_BLOCK_SIZES[class_idx];
        }
        node
    }

    #[inline]
    pub(crate) unsafe fn push(&mut self, class_idx: usize, node: *mut SlabNode) {
        debug_assert!(!self.is_full(class_idx));
        self.bins[class_idx].push(node);
        self.free_bytes += CLASS_BLOCK_SIZES[class_idx];
    }

    pub(crate) fn is_full(&self, class_idx: usize) -> bool {
        self.bins[class_idx].count == MAG_CAP[class_idx]
    }

    /// Detach up to `limit` nodes for coalescing in the shared free list.
    pub(crate) unsafe fn take_batch(&mut self, class_idx: usize, limit: usize) -> *mut SlabNode {
        let mut head = ptr::null_mut();
        for _ in 0..limit {
            let node = self.pop(class_idx);
            if node.is_null() {
                break;
            }
            (*node).next = head;
            head = node;
        }
        head
    }
}

pub(crate) struct HeapInner {
    free_list: usize,
    pub(crate) total_bytes: usize,
    pub(crate) free_bytes: usize,
    free_blocks: usize,
    pub(crate) telemetry: AllocatorTelemetry,
}

impl HeapInner {
    pub(crate) const fn new() -> Self {
        Self {
            free_list: 0,
            total_bytes: 0,
            free_bytes: 0,
            free_blocks: 0,
            telemetry: AllocatorTelemetry::new(),
        }
    }

    pub(crate) fn add_bootstrap(&mut self, heap_start: usize, heap_size: usize) {
        let aligned_start = align_up(heap_start, core::mem::align_of::<FreeBlock>());
        let trim = aligned_start - heap_start;
        let usable = heap_size.saturating_sub(trim) & !(core::mem::align_of::<FreeBlock>() - 1);
        let initial_block = aligned_start as *mut FreeBlock;
        unsafe {
            (*initial_block).size = usable;
            (*initial_block).next = ptr::null_mut();
        }
        self.free_list = initial_block as usize;
        self.total_bytes = usable;
        self.free_bytes = usable;
        self.free_blocks = 1;
    }

    /// Insert by address and coalesce adjacent free regions.
    pub(crate) unsafe fn add_free_region(&mut self, start: usize, size: usize) {
        self.free_bytes += size;
        self.free_blocks += 1;
        let block = start as *mut FreeBlock;
        (*block).size = size;

        let mut current = self.free_list as *mut FreeBlock;
        let mut previous: *mut FreeBlock = ptr::null_mut();
        while !current.is_null() && (current as usize) < start {
            previous = current;
            current = (*current).next;
        }

        (*block).next = current;
        if previous.is_null() {
            self.free_list = block as usize;
        } else {
            (*previous).next = block;
        }

        // Merge the following region before checking the preceding region.
        let next = (*block).next;
        if !next.is_null() && start + size == next as usize {
            self.free_blocks -= 1;
            (*block).size += (*next).size;
            (*block).next = (*next).next;
        }
        if !previous.is_null() && (previous as usize) + (*previous).size == block as usize {
            self.free_blocks -= 1;
            (*previous).size += (*block).size;
            (*previous).next = (*block).next;
        }
    }

    /// Take a contiguous run of up to one refill batch from the free list.
    /// Each block can later be returned and coalesced independently.
    pub(crate) unsafe fn refill_class(&mut self, class_idx: usize) -> (usize, usize) {
        let block_size = CLASS_BLOCK_SIZES[class_idx];
        let mut current_ptr = self.free_list as *mut FreeBlock;
        let mut prev_ptr: *mut FreeBlock = ptr::null_mut();

        while !current_ptr.is_null() {
            let current = &mut *current_ptr;
            let block_start = current_ptr as usize;
            let count = (current.size / block_size).min(REFILL_BATCH[class_idx]);
            if count != 0 {
                let bytes = count * block_size;
                let remaining = current.size - bytes;
                let replacement = if remaining != 0 {
                    let next = (block_start + bytes) as *mut FreeBlock;
                    (*next).size = remaining;
                    (*next).next = current.next;
                    next
                } else {
                    self.free_blocks -= 1;
                    current.next
                };
                if prev_ptr.is_null() {
                    self.free_list = replacement as usize;
                } else {
                    (*prev_ptr).next = replacement;
                }
                self.free_bytes -= bytes;
                return (block_start, count);
            }
            prev_ptr = current_ptr;
            current_ptr = current.next;
        }
        (0, 0)
    }

    pub(crate) unsafe fn reclaim_class(&mut self, class_idx: usize, mut head: *mut SlabNode) {
        while !head.is_null() {
            let next = (*head).next;
            self.add_free_region(head as usize, CLASS_BLOCK_SIZES[class_idx]);
            head = next;
        }
    }

    pub(crate) unsafe fn alloc_from_free_list(&mut self, layout: Layout) -> *mut u8 {
        let payload_size = layout.size().max(1);
        let user_align = layout
            .align()
            .max(core::mem::align_of::<AllocationHeader>());
        let minimum_free = core::mem::size_of::<FreeBlock>();

        let mut current_ptr = self.free_list as *mut FreeBlock;
        let mut prev_ptr: *mut FreeBlock = ptr::null_mut();

        while !current_ptr.is_null() {
            let current = &mut *current_ptr;

            let block_start = current_ptr as usize;
            let block_end = match block_start.checked_add(current.size) {
                Some(end) => end,
                None => return ptr::null_mut(),
            };
            let user_addr = align_up(block_start + HEADER_SIZE, user_align);
            let requested_end = match user_addr.checked_add(payload_size) {
                Some(end) => align_up(end, core::mem::align_of::<FreeBlock>()),
                None => return ptr::null_mut(),
            };

            if requested_end <= block_end {
                let remaining_size = block_end - requested_end;
                let (allocated_end, replacement) = if remaining_size >= minimum_free {
                    let next = requested_end as *mut FreeBlock;
                    (*next).size = remaining_size;
                    (*next).next = current.next;
                    (requested_end, next)
                } else {
                    // A tail too small for FreeBlock belongs to this allocation.
                    self.free_blocks -= 1;
                    (block_end, current.next)
                };

                let header_addr = user_addr - HEADER_SIZE;
                let prefix_size = header_addr - block_start;
                let allocation_start = if prefix_size >= MIN_REUSABLE_ALIGNMENT_PREFIX {
                    // The alignment prefix can still serve smaller allocations.
                    current.size = prefix_size;
                    current.next = replacement;
                    self.free_blocks += 1;
                    header_addr
                } else {
                    if prev_ptr.is_null() {
                        self.free_list = replacement as usize;
                    } else {
                        (*prev_ptr).next = replacement;
                    }
                    block_start
                };

                let header = header_addr as *mut AllocationHeader;
                let block_size = allocated_end - allocation_start;
                self.free_bytes -= block_size;
                (*header).block_start = allocation_start;
                (*header).block_size = block_size;
                return user_addr as *mut u8;
            }

            prev_ptr = current_ptr;
            current_ptr = current.next;
        }

        ptr::null_mut()
    }

    pub(crate) unsafe fn dealloc_large(&mut self, block_start: usize, block_size: usize) {
        self.add_free_region(block_start, block_size);
    }

    pub(crate) fn stats(&self, cached_free_bytes: usize) -> KernelHeapStats {
        let free_bytes = (self.free_bytes + cached_free_bytes).min(self.total_bytes);
        KernelHeapStats {
            total_bytes: self.total_bytes as u64,
            free_bytes: free_bytes as u64,
            used_bytes: (self.total_bytes - free_bytes) as u64,
            free_blocks: self.free_blocks as u64,
        }
    }
}

#[inline]
pub(crate) unsafe fn write_slab_header(node: *mut SlabNode, class_idx: usize) -> *mut u8 {
    let block_start = node as usize;
    let header = block_start as *mut AllocationHeader;
    (*header).block_start = block_start;
    (*header).block_size = SLAB_TAG | class_idx;
    (block_start + HEADER_SIZE) as *mut u8
}

#[inline]
pub(crate) unsafe fn decode_header(ptr: *mut u8) -> (usize, usize, Option<usize>) {
    let header = (ptr as usize - HEADER_SIZE) as *const AllocationHeader;
    let block_start = (*header).block_start;
    let raw_size = (*header).block_size;
    if (raw_size & SLAB_TAG) != 0 {
        (block_start, 0, Some(raw_size & CLASS_INDEX_MASK))
    } else {
        (block_start, raw_size, None)
    }
}

#[inline]
pub(crate) fn flush_half_count(class_idx: usize) -> usize {
    (MAG_CAP[class_idx] / 2).max(1)
}

#[inline]
pub(crate) fn align_up(addr: usize, align: usize) -> usize {
    (addr + align - 1) & !(align - 1)
}

#[inline]
pub(crate) fn align_up_checked(value: usize, align: usize) -> Option<usize> {
    value.checked_add(align - 1).map(|v| v & !(align - 1))
}
