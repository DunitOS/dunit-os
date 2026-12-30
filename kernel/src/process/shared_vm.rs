//! Registry references keep shared IDs live. Immutable backing snapshots
//! keep the frames alive independently while a mapper or DMA caller uses them.

use super::{
    with_current_process, with_current_process_mut, ProcessError, ProcessState, USER_PAGE_SIZE,
};
use crate::handle::{HandleObject, RIGHT_MAP, RIGHT_READ, RIGHT_TRANSFER, RIGHT_WRITE};
use crate::memory::{pmm::get_pmm, vmm};
use crate::sync::SpinLock;
use alloc::{collections::BTreeMap, sync::Arc};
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

pub(crate) type SharedBacking = crate::memory::pmm::SharedBacking<'static>;

struct SharedObject {
    backing: Arc<SharedBacking>,
    refs: usize,
    destination: Destination,
}

pub(super) enum Pin {
    Device,
    Mapping(Destination),
}

pub(super) fn pin(id: u64, pin: Pin) -> Result<Arc<SharedBacking>, ProcessError> {
    let mut objects = objects();
    let object = objects.get_mut(&id).ok_or(ProcessError::InvalidMemoryRange)?;
    let required = match pin {
        Pin::Device => Destination::Handle,
        Pin::Mapping(origin) => origin,
    };
    if object.destination != required {
        return Err(ProcessError::InvalidMemoryRange);
    }
    let count = match pin {
        Pin::Device => 1,
        Pin::Mapping(_) => object.backing.frames().len(),
    };
    object.refs = object.refs.checked_add(count).ok_or(ProcessError::OutOfMemory)?;
    Ok(Arc::clone(&object.backing))
}

pub(super) fn frame_count(id: u64) -> Option<usize> {
    objects().get(&id).map(|object| object.backing.frames().len())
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
    let mut backing = Arc::try_new(SharedBacking::empty(pmm))
        .map_err(|_| ProcessError::OutOfMemory)?;
    let owner = Arc::get_mut(&mut backing).unwrap();
    owner.try_reserve_exact(pages).map_err(|_| ProcessError::OutOfMemory)?;
    for _ in 0..pages {
        let frame = pmm.alloc_frame_reclaim().ok_or(ProcessError::OutOfMemory)?;
        unsafe {
            core::ptr::write_bytes(vmm::phys_to_virt(frame.as_usize()) as *mut u8, 0, USER_PAGE_SIZE);
        }
        unsafe { owner.push_allocated(frame) };
    }
    Ok(backing)
}

/// Register zeroed frames with one reference for the calling owner or handle.
fn publish(backing: Arc<SharedBacking>, destination: Destination) -> u64 {
    let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
    objects().insert(id, SharedObject { backing, refs: 1, destination });
    id
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Destination {
    Vm,
    Handle,
    Sealed,
}

pub(crate) const SEALED_MAX_BYTES: usize = 64 * 1024;
const MAX_SEALED_BACKINGS: usize = 128;

/// A single private registry reference owned by an Arc-backed descriptor.
/// No raw id is returned to userspace. Mapped pages retain their own refs.
pub(crate) struct SealedBuffer {
    id: Option<u64>,
    len: usize,
}

impl core::fmt::Debug for SealedBuffer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SealedBuffer").finish_non_exhaustive()
    }
}

impl SealedBuffer {
    pub(crate) fn len(&self) -> usize { self.len }
    pub(super) fn id(&self) -> Option<u64> { self.id }
}

impl Drop for SealedBuffer {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            release(id, 1);
        }
    }
}

/// Copy from already checked, owned kernel bytes into new zeroed backing.
/// There is never a user-writable alias of these frames.
pub(crate) fn create_sealed_copy(bytes: &[u8]) -> Result<Arc<SealedBuffer>, ProcessError> {
    if bytes.is_empty() || bytes.len() > SEALED_MAX_BYTES {
        return Err(ProcessError::InvalidMemoryRange);
    }
    let mut descriptor = Arc::try_new(SealedBuffer { id: None, len: bytes.len() })
        .map_err(|_| ProcessError::OutOfMemory)?;
    let backing = prepare(bytes.len())?;
    for (frame, chunk) in backing.frames().iter().zip(bytes.chunks(USER_PAGE_SIZE)) {
        // Fresh exclusively owned zeroed kernel frames are not registered or
        // mapped into any userspace before this copy completes.
        unsafe {
            core::ptr::copy_nonoverlapping(chunk.as_ptr(),
                vmm::phys_to_virt(frame.as_usize()) as *mut u8, chunk.len());
        }
    }
    let id = {
        let mut registry = objects();
        if registry.values().filter(|o| o.destination == Destination::Sealed).count() >= MAX_SEALED_BACKINGS {
            drop(registry);
            return Err(ProcessError::OutOfMemory);
        }
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        registry.insert(id, SharedObject { backing, refs: 1, destination: Destination::Sealed });
        id
    };
    Arc::get_mut(&mut descriptor).unwrap().id = Some(id);
    Ok(descriptor)
}

pub(crate) fn create_current(length: usize, destination: Destination) -> Result<u64, ProcessError> {
    if destination == Destination::Sealed {
        return Err(ProcessError::InvalidMemoryRange);
    }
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
        let id = publish(backing.take().unwrap(), destination);
        Ok(match destination {
            Destination::Vm => {
                process.shared_owned.push(id);
                id
            }
            Destination::Handle => process.handle_table.insert(
                HandleObject::SharedFrames { id },
                RIGHT_READ | RIGHT_WRITE | RIGHT_MAP | RIGHT_TRANSFER,
            ) as u64,
            Destination::Sealed => unreachable!("checked before publication"),
        })
    }).ok_or(ProcessError::NoCurrentProcess)?
}

#[cfg(feature = "boot-smoke-tests")]
pub(super) fn map_probe_page(process: &mut super::Process) -> (usize, Arc<SharedBacking>) {
    let backing = prepare(USER_PAGE_SIZE).unwrap();
    let id = publish(Arc::clone(&backing), Destination::Vm);
    let address = process.map_shared_vm(id, 0, true).unwrap();
    release(id, 1);
    (address, backing)
}

#[cfg(feature = "boot-smoke-tests")]
pub(crate) fn run_lifetime_smoke() {
    let count = 129;
    let pmm = get_pmm().unwrap();
    let id = publish(prepare(count * USER_PAGE_SIZE).unwrap(), Destination::Handle);
    let device = pin(id, Pin::Device).unwrap();
    let mapping = pin(id, Pin::Mapping(Destination::Handle)).unwrap();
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
    let id = publish(prepare(USER_PAGE_SIZE).unwrap(), Destination::Handle);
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
