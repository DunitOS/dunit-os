//! Registry references keep shared IDs live. Immutable backing snapshots
//! keep the frames alive independently while a mapper or DMA caller uses them.

use super::{
    with_current_process, with_current_process_mut, ProcessError, ProcessState, USER_PAGE_SIZE,
};
use crate::handle::{HandleObject, RIGHT_MAP, RIGHT_READ, RIGHT_TRANSFER, RIGHT_WRITE};
use crate::memory::{pmm::{get_pmm, PhysicalAddress}, vmm};
use crate::sync::SpinLock;
use alloc::{collections::BTreeMap, sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static OBJECTS: SpinLock<BTreeMap<u64, SharedObject>> =
    SpinLock::new(BTreeMap::new());

#[cfg(all(feature = "boot-smoke-tests", target_os = "none"))]
fn objects() -> crate::ipc::profile::Guard<'static, BTreeMap<u64, SharedObject>> {
    use crate::ipc::profile;
    profile::lock(&OBJECTS, profile::Kind::SharedRegistry)
}

#[cfg(not(all(feature = "boot-smoke-tests", target_os = "none")))]
fn objects() -> crate::sync::SpinLockGuard<'static, BTreeMap<u64, SharedObject>> {
    OBJECTS.lock()
}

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
    let mut objects = objects();
    let object = objects.get_mut(&id).ok_or(ProcessError::InvalidMemoryRange)?;
    let count = match pin {
        Pin::Device => 1,
        Pin::Mapping => object.backing.frames.len(),
    };
    object.refs = object.refs.checked_add(count).ok_or(ProcessError::OutOfMemory)?;
    Ok(Arc::clone(&object.backing))
}

pub(super) fn frame_count(id: u64) -> Option<usize> {
    objects().get(&id).map(|object| object.backing.frames.len())
}

pub(super) fn retain_handle(id: u64) {
    if let Some(object) = objects().get_mut(&id) {
        object.refs += 1;
    }
}

pub(super) fn detach(id: u64, count: usize) -> Option<Arc<SharedBacking>> {
    let mut objects = objects();
    let object = objects.get_mut(&id)?;
    object.refs -= count;
    if object.refs != 0 {
        return None;
    }
    objects.remove(&id).map(|object| object.backing)
}

pub(super) fn release(id: u64, count: usize) {
    drop(detach(id, count));
}

fn prepare(length: usize) -> Result<Arc<SharedBacking>, ProcessError> {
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
    Ok(backing)
}

/// Register zeroed frames with one reference for the calling owner or handle.
fn publish(backing: Arc<SharedBacking>) -> u64 {
    let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
    objects().insert(id, SharedObject { backing, refs: 1 });
    id
}

pub(crate) enum Destination {
    Vm,
    Handle,
}

pub(crate) fn create_current(length: usize, destination: Destination) -> Result<u64, ProcessError> {
    let owner = with_current_process(|process| (!process.is_kernel).then_some(process.pid))
        .ok_or(ProcessError::NoCurrentProcess)?
        .ok_or(ProcessError::InvalidMemoryRange)?;

    #[cfg(feature = "boot-smoke-tests")]
    assert!(crate::sync::interrupts_enabled(), "shared backing preparation masks IRQs");
    let mut backing = Some(prepare(length)?);

    // Keep failed candidates in the outer scope. Publication and insertion
    // share the task lock, and failed publication drops the frames afterward.
    with_current_process_mut(|process| {
        if process.pid != owner || matches!(process.state, ProcessState::Dead | ProcessState::Reaped) {
            return Err(ProcessError::NoCurrentProcess);
        }
        if matches!(destination, Destination::Vm) {
            process.shared_owned.try_reserve(1).map_err(|_| ProcessError::OutOfMemory)?;
        }
        let id = publish(backing.take().unwrap());
        Ok(match destination {
            Destination::Vm => {
                process.shared_owned.push(id);
                id
            }
            Destination::Handle => process.handle_table.insert(
                HandleObject::SharedFrames { id },
                RIGHT_READ | RIGHT_WRITE | RIGHT_MAP | RIGHT_TRANSFER,
            ) as u64,
        })
    }).ok_or(ProcessError::NoCurrentProcess)?
}

#[cfg(feature = "boot-smoke-tests")]
pub(super) fn map_probe_page(process: &mut super::Process) -> (usize, Arc<SharedBacking>) {
    let backing = prepare(USER_PAGE_SIZE).unwrap();
    let id = publish(Arc::clone(&backing));
    let address = process.map_shared_vm(id, 0, true).unwrap();
    release(id, 1);
    (address, backing)
}

#[cfg(feature = "boot-smoke-tests")]
pub(crate) fn run_lifetime_smoke() {
    let count = 129;
    let pmm = get_pmm().unwrap();
    let id = publish(prepare(count * USER_PAGE_SIZE).unwrap());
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

    let baseline = pmm.available_memory();
    let id = publish(prepare(USER_PAGE_SIZE).unwrap());
    let transfer = super::TransferredHandle::new(crate::handle::HandleEntry {
        object: HandleObject::SharedFrames { id },
        rights: RIGHT_READ | RIGHT_TRANSFER,
    });
    assert_eq!(frame_count(id), Some(1));
    drop(transfer);
    assert_eq!(frame_count(id), None);
    assert_eq!(pmm.available_memory(), baseline);
    crate::serial_write("[SHARED-VM] backing pinned through last reader and reclaimed OK\r\n");
}
