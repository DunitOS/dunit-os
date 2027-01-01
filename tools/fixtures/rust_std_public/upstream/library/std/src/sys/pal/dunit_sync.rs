#![forbid(unsafe_op_in_unsafe_fn)]
//! Pin-aware standard-library synchronization on the exact native Dunit
//! pthread ABI. Reuses the existing portable pthread and queue wrappers;
//! no Linux futex, no single-threaded fallback.
use crate::pin::Pin;
use crate::sys::pal::{dunit_threads as native,dunit_time};
use crate::time::Duration;

fn check(result:Result<(),i32>){if let Err(rc)=result{rtabort!("native Dunit synchronization failed: {rc}")}}

pub struct Mutex { raw:native::Mutex }
impl !Unpin for Mutex {}
unsafe impl Send for Mutex {}
unsafe impl Sync for Mutex {}
impl Mutex {
    pub fn new()->Self{Self{raw:native::Mutex::new()}}
    /// Stable and not yet used; no concurrent operations.
    pub unsafe fn init(self:Pin<&mut Self>){check(unsafe{self.raw.init_normal()})}
    pub unsafe fn lock(self:Pin<&Self>){check(unsafe{self.raw.lock()})}
    pub unsafe fn try_lock(self:Pin<&Self>)->bool{match unsafe{self.raw.try_lock()}{
        Ok(())=>true,Err(libc::EBUSY)=>false,Err(rc)=>rtabort!("native Dunit mutex trylock failed: {rc}"),
    }}
    pub unsafe fn unlock(self:Pin<&Self>){check(unsafe{self.raw.unlock()})}
}
impl Drop for Mutex {fn drop(&mut self){check(unsafe{self.raw.destroy()})}}

pub struct Condvar { raw:native::Condvar }
impl !Unpin for Condvar {}
unsafe impl Send for Condvar {}
unsafe impl Sync for Condvar {}
impl Condvar {
    // Conservative: the portable wrapper also verifies elapsed monotonic time.
    pub const PRECISE_TIMEOUT:bool=false;
    pub fn new()->Self{Self{raw:native::Condvar::new()}}
    pub unsafe fn init(self:Pin<&mut Self>){check(unsafe{self.raw.init_monotonic()})}
    pub unsafe fn notify_one(self:Pin<&Self>){check(unsafe{self.raw.signal()})}
    pub unsafe fn notify_all(self:Pin<&Self>){check(unsafe{self.raw.broadcast()})}
    pub unsafe fn wait(self:Pin<&Self>,mutex:Pin<&Mutex>){check(unsafe{self.raw.wait(&mutex.raw)})}
    pub unsafe fn wait_timeout(self:Pin<&Self>,mutex:Pin<&Mutex>,dur:Duration)->bool{
        let now=match dunit_time::try_clock(dunit_time::CLOCK_MONOTONIC){
            Ok(value)=>value,Err(rc)=>rtabort!("native Dunit monotonic clock failed: {rc}"),
        };
        // The current native musl relative wait converts to signed milliseconds.
        // Bound each wait, report clamped deadlines as permissible spurious wakes.
        const CHUNK:Duration=Duration::from_secs(86_400);
        let deadline=now.checked_add(dur.min(CHUNK)).unwrap_or_else(||rtabort!("native Dunit condition deadline overflow"));
        match unsafe{self.raw.wait_until(&mutex.raw,deadline)}{
            Ok(value)=>value||dur>CHUNK,Err(rc)=>rtabort!("native Dunit condition wait failed: {rc}"),
        }
    }
}
impl Drop for Condvar {fn drop(&mut self){check(unsafe{self.raw.destroy()})}}
