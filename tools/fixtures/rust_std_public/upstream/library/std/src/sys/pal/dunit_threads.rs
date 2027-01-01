//! Direct x86_64 Dunit-musl pthread ABI. Not a Unix target alias.
//! Exact layout is checked by the companion C witness against Dunit headers.
//! Raw operations require their native pthread ownership/lifetime contracts.
use core::{cell::UnsafeCell, ffi::{c_int,c_void}, mem::MaybeUninit, ptr};

pub type ThreadId = *mut c_void;
pub type Entry = extern "C" fn(*mut c_void) -> *mut c_void;
pub type Key = u32;
pub type Destructor = unsafe extern "C" fn(*mut c_void);

#[repr(C, align(8))]
struct Attr([usize; 7]);
#[repr(C)]
struct SyncAttr(u32);
#[repr(C)]
struct Timeout { sec: i64, nsec: i64 }
#[repr(C, align(8))]
pub struct Mutex(UnsafeCell<[usize; 5]>);
#[repr(C, align(8))]
pub struct Condvar(UnsafeCell<[usize; 6]>);
unsafe impl Sync for Mutex {}
unsafe impl Sync for Condvar {}

unsafe extern "C" {
    fn pthread_attr_init(attr: *mut Attr) -> c_int;
    fn pthread_attr_destroy(attr: *mut Attr) -> c_int;
    fn pthread_attr_setstacksize(attr: *mut Attr, size: usize) -> c_int;
    fn pthread_create(out: *mut ThreadId, attr: *const Attr, entry: Entry, data: *mut c_void) -> c_int;
    fn pthread_join(id: ThreadId, result: *mut *mut c_void) -> c_int;
    fn pthread_detach(id: ThreadId) -> c_int;
    fn pthread_self() -> ThreadId;
    fn pthread_key_create(out: *mut Key, dtor: Option<Destructor>) -> c_int;
    fn pthread_key_delete(key: Key) -> c_int;
    fn pthread_setspecific(key: Key, value: *const c_void) -> c_int;
    fn pthread_getspecific(key: Key) -> *mut c_void;
    fn pthread_mutexattr_init(attr:*mut SyncAttr)->c_int;
    fn pthread_mutexattr_settype(attr:*mut SyncAttr,kind:c_int)->c_int;
    fn pthread_mutexattr_destroy(attr:*mut SyncAttr)->c_int;
    fn pthread_mutex_init(m:*mut c_void,attr:*const SyncAttr)->c_int;
    fn pthread_mutex_destroy(m:*mut c_void)->c_int;
    fn pthread_condattr_init(attr:*mut SyncAttr)->c_int;
    fn pthread_condattr_setclock(attr:*mut SyncAttr,clock:c_int)->c_int;
    fn pthread_condattr_destroy(attr:*mut SyncAttr)->c_int;
    fn pthread_cond_init(c:*mut c_void,attr:*const SyncAttr)->c_int;
    fn pthread_cond_destroy(c:*mut c_void)->c_int;
    fn pthread_cond_timedwait(c:*mut c_void,m:*mut c_void,timeout:*const Timeout)->c_int;
    fn pthread_mutex_lock(m: *mut c_void) -> c_int;
    fn pthread_mutex_trylock(m: *mut c_void) -> c_int;
    fn pthread_mutex_unlock(m: *mut c_void) -> c_int;
    fn pthread_cond_wait(c: *mut c_void, m: *mut c_void) -> c_int;
    fn pthread_cond_signal(c: *mut c_void) -> c_int;
    fn pthread_cond_broadcast(c: *mut c_void) -> c_int;
    fn sched_yield() -> c_int;
}
fn status(rc: c_int) -> Result<(), c_int> { if rc == 0 { Ok(()) } else { Err(rc) } }

/// The caller owns callback state until successfully started, then the
/// entry owns it; on failure pthread_create has not consumed it.
pub unsafe fn spawn(stack: usize, entry: Entry, data: *mut c_void) -> Result<ThreadId,c_int> {
    let mut attr = MaybeUninit::<Attr>::uninit();
    status(unsafe { pthread_attr_init(attr.as_mut_ptr()) })?;
    let attr = attr.as_mut_ptr();
    let mut id = ptr::null_mut();
    let rc = unsafe { pthread_attr_setstacksize(attr, stack) };
    let rc = if rc == 0 { unsafe { pthread_create(&mut id, attr, entry, data) } } else { rc };
    // musl pthread_attr_destroy is a no-op, documented to return zero.
    // Once creation succeeded the caller must retain the real handle.
    let destroy = unsafe { pthread_attr_destroy(attr) };
    if rc != 0 { return Err(rc); }
    if destroy!=0 { rtabort!("native Dunit thread attribute cleanup failed: {destroy}"); }
    Ok(id)
}
/// Requires a live, exclusively owned, joinable handle.
pub unsafe fn join(id: ThreadId) -> Result<*mut c_void,c_int> {
    let mut result = ptr::null_mut();
    status(unsafe { pthread_join(id, &mut result) })?;
    Ok(result)
}
/// Requires a live, exclusively owned, joinable handle. Kernel lifetime
/// of detached threads is not qualified by the current witness.
pub unsafe fn detach(id: ThreadId) -> Result<(),c_int> { status(unsafe { pthread_detach(id) }) }
pub fn current() -> ThreadId { unsafe { pthread_self() } }
pub fn yield_now() -> Result<(),c_int> {
    let rc=unsafe { sched_yield() };
    if rc == 0 { Ok(()) } else { Err(super::dunit_abi::errno()) }
}
pub fn create_key(dtor: Option<Destructor>) -> Result<Key,c_int> {
    let mut key = 0;
    status(unsafe { pthread_key_create(&mut key, dtor) })?;
    Ok(key)
}
/// Key is live and not concurrently deleted. The destructor owns the
/// pointed-to value only under the caller's explicit association contract.
pub unsafe fn set_key(key: Key, value: *mut c_void) -> Result<(),c_int> {
    status(unsafe { pthread_setspecific(key,value) })
}
pub unsafe fn get_key(key: Key) -> *mut c_void { unsafe { pthread_getspecific(key) } }
pub unsafe fn delete_key(key: Key) -> Result<(),c_int> { status(unsafe { pthread_key_delete(key) }) }

impl Mutex {
    /// Matches PTHREAD_MUTEX_INITIALIZER of this exact native musl.
    pub const fn new() -> Self { Self(UnsafeCell::new([0;5])) }
    fn raw(&self) -> *mut c_void { self.0.get().cast() }
    /// One-time initialization at a stable address. The native normal mutex
    /// explicitly forbids lock elision/reentrant ownership.
    pub unsafe fn init_normal(&self)->Result<(),c_int>{
        let mut attr=MaybeUninit::<SyncAttr>::uninit();let attr=attr.as_mut_ptr();
        status(unsafe{pthread_mutexattr_init(attr)})?;
        let rc=unsafe{pthread_mutexattr_settype(attr,0)}; // PTHREAD_MUTEX_NORMAL
        let rc=if rc==0{unsafe{pthread_mutex_init(self.raw(),attr)}}else{rc};
        let cleanup=unsafe{pthread_mutexattr_destroy(attr)};
        status(rc)?;status(cleanup)
    }
    pub unsafe fn destroy(&self)->Result<(),c_int>{status(unsafe{pthread_mutex_destroy(self.raw())})}
    // Must stay at one address during any operation; caller owns lock
    // pairing and must not release while waiters still use this storage.
    pub unsafe fn lock(&self) -> Result<(),c_int> { status(unsafe { pthread_mutex_lock(self.raw()) }) }
    pub unsafe fn try_lock(&self) -> Result<(),c_int> { status(unsafe { pthread_mutex_trylock(self.raw()) }) }
    pub unsafe fn unlock(&self) -> Result<(),c_int> { status(unsafe { pthread_mutex_unlock(self.raw()) }) }
}
impl Condvar {
    /// Matches PTHREAD_COND_INITIALIZER; address must remain stable.
    pub const fn new() -> Self { Self(UnsafeCell::new([0;6])) }
    fn raw(&self) -> *mut c_void { self.0.get().cast() }
    /// One-time initialization at a stable address using the native monotonic clock.
    pub unsafe fn init_monotonic(&self)->Result<(),c_int>{
        let mut attr=MaybeUninit::<SyncAttr>::uninit();let attr=attr.as_mut_ptr();
        status(unsafe{pthread_condattr_init(attr)})?;
        let rc=unsafe{pthread_condattr_setclock(attr,super::dunit_time::CLOCK_MONOTONIC)};
        let rc=if rc==0{unsafe{pthread_cond_init(self.raw(),attr)}}else{rc};
        let cleanup=unsafe{pthread_condattr_destroy(attr)};
        status(rc)?;status(cleanup)
    }
    pub unsafe fn destroy(&self)->Result<(),c_int>{status(unsafe{pthread_cond_destroy(self.raw())})}
    pub unsafe fn wait_until(&self,mutex:&Mutex,deadline:super::dunit_time::Stamp)->Result<bool,c_int>{
        let timeout=Timeout{sec:deadline.seconds(),nsec:i64::from(deadline.nanos())};
        match unsafe{pthread_cond_timedwait(self.raw(),mutex.raw(),&timeout)}{
            0=>Ok(true),110=>Ok(false),e=>Err(e), // ETIMEDOUT
        }
    }
    /// Requires caller ownership of mutex and no concurrent destruction.
    /// Always loop over the associated predicate.
    pub unsafe fn wait(&self, mutex: &Mutex) -> Result<(),c_int> {
        status(unsafe { pthread_cond_wait(self.raw(),mutex.raw()) })
    }
    pub unsafe fn signal(&self) -> Result<(),c_int> { status(unsafe { pthread_cond_signal(self.raw()) }) }
    pub unsafe fn broadcast(&self) -> Result<(),c_int> { status(unsafe { pthread_cond_broadcast(self.raw()) }) }
}
