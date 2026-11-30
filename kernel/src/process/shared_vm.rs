//! Registry references keep shared IDs live. Immutable backing snapshots
//! keep the frames alive independently while a mapper or DMA caller uses them.

use super::{ProcessError, USER_PAGE_SIZE};
use crate::memory::{pmm::{get_pmm, PhysicalAddress}, vmm};
use crate::sync::IrqSafeSpinLock;
use alloc::{collections::BTreeMap, sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static OBJECTS: IrqSafeSpinLock<BTreeMap<u64, SharedObject>> =
    IrqSafeSpinLock::new(BTreeMap::new());

pub(crate) struct SharedBacking {
    frames: Vec<PhysicalAddress>,
}

impl SharedBacking {
    pub(crate) fn frames(&self) -> &[PhysicalAddress] {
        &self.frames
    }
}

impl Drop for SharedBacking {
    fn drop(&mut self) {
        if let Some(pmm) = get_pmm() {
            for &frame in &self.frames {
                pmm.free_frame(frame);
            }
        }
    }
}

struct SharedObject {
    backing: Arc<SharedBacking>,
    refs: usize,
}

pub(super) enum Pin {
    Device,
    Mapping,
}

pub(super) fn pin(id: u64, pin: Pin) -> Result<Arc<SharedBacking>, ProcessError> {
    let mut objects = OBJECTS.lock();
    let object = objects.get_mut(&id).ok_or(ProcessError::InvalidMemoryRange)?;
    let count = match pin {
        Pin::Device => 1,
        Pin::Mapping => object.backing.frames.len(),
    };
    object.refs = object.refs.checked_add(count).ok_or(ProcessError::OutOfMemory)?;
    Ok(Arc::clone(&object.backing))
}

pub(super) fn frame_count(id: u64) -> Option<usize> {
    OBJECTS.lock().get(&id).map(|object| object.backing.frames.len())
}

pub(super) fn retain_handle(id: u64) {
    if let Some(object) = OBJECTS.lock().get_mut(&id) {
        object.refs += 1;
    }
}

pub(super) fn release(id: u64, count: usize) {
    let retired = {
        let mut objects = OBJECTS.lock();
        let Some(object) = objects.get_mut(&id) else {
            return;
        };
        object.refs -= count;
        if object.refs != 0 {
            return;
        }
        objects.remove(&id)
    };
    drop(retired);
}

/// Register zeroed frames with one reference for the calling owner or handle.
pub(super) fn allocate(length: usize) -> Result<u64, ProcessError> {
    let length = length.checked_add(USER_PAGE_SIZE - 1)
        .map(|value| value & !(USER_PAGE_SIZE - 1))
        .ok_or(ProcessError::InvalidMemoryRange)?;
    if length == 0 || length > 64 * 1024 * 1024 {
        return Err(ProcessError::InvalidMemoryRange);
    }
    let pmm = get_pmm().ok_or(ProcessError::OutOfMemory)?;
    let pages = length / USER_PAGE_SIZE;
    let mut backing = Arc::try_new(SharedBacking { frames: Vec::new() })
        .map_err(|_| ProcessError::OutOfMemory)?;
    let frames = &mut Arc::get_mut(&mut backing).unwrap().frames;
    frames.try_reserve_exact(pages).map_err(|_| ProcessError::OutOfMemory)?;
    for _ in 0..pages {
        let frame = pmm.alloc_frame_reclaim().ok_or(ProcessError::OutOfMemory)?;
        unsafe {
            core::ptr::write_bytes(vmm::phys_to_virt(frame.as_usize()) as *mut u8, 0, USER_PAGE_SIZE);
        }
        frames.push(frame);
    }
    let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
    OBJECTS.lock().insert(id, SharedObject { backing, refs: 1 });
    Ok(id)
}

#[cfg(feature = "boot-smoke-tests")]
pub(crate) fn run_lifetime_smoke() {
    let count = 129;
    let pmm = get_pmm().unwrap();
    let id = allocate(count * USER_PAGE_SIZE).unwrap();
    let device = pin(id, Pin::Device).unwrap();
    let mapping = pin(id, Pin::Mapping).unwrap();
    assert!(Arc::ptr_eq(&device, &mapping));
    let available = pmm.available_memory();

    release(id, 1);
    release(id, count);
    drop(mapping);
    assert_eq!(frame_count(id), Some(count));
    assert_eq!(pmm.available_memory(), available);

    release(id, 1);
    assert_eq!(frame_count(id), None);
    assert_eq!(pmm.available_memory(), available);
    drop(device);
    assert_eq!(pmm.available_memory(), available + count * USER_PAGE_SIZE);
    crate::serial_write("[SHARED-VM] backing pinned through last reader and reclaimed OK\r\n");
}
