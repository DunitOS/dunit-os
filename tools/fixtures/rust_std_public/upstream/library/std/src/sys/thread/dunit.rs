//! Dunit public thread adapter selected only by the experimental std profile.
//! Native TLS and synchronization are explicit; no Linux identity or fake count.
use crate::io;
use crate::thread::ThreadInit;
use crate::time::Duration;
use crate::sys::pal::{dunit_threads as native,dunit_time};
use core::{ffi::c_void, mem::ManuallyDrop,ptr};

pub const DEFAULT_MIN_STACK_SIZE: usize = 2 * 1024 * 1024;

pub struct Thread {
    id: native::ThreadId,
}
unsafe impl Send for Thread {}
unsafe impl Sync for Thread {}
impl Thread {
    // SAFETY: see thread::Builder::spawn_unchecked. No callbacks are allowed
    // to unwind through the C ABI.
    pub unsafe fn new(stack: usize, init: Box<ThreadInit>) -> io::Result<Thread> {
        extern "C" fn start(data:*mut c_void)->*mut c_void {
            let init=unsafe { Box::from_raw(data.cast::<ThreadInit>()) };
            let run=init.init();
            run();
            ptr::null_mut()
        }
        let data=Box::into_raw(init);
        let stack=stack.max(2048); // Exact Dunit musl PTHREAD_STACK_MIN; smaller stacks unqualified.
        match unsafe { native::spawn(stack,start,data.cast()) } {
            Ok(id)=>Ok(Thread{id}),
            Err(err)=>{
                // Native create failed and has not transferred the state.
                unsafe { drop(Box::from_raw(data)); }
                Err(io::Error::from_raw_os_error(err))
            }
        }
    }
    pub fn join(self) {
        let id=ManuallyDrop::new(self).id;
        if let Err(e)=unsafe { native::join(id) } {
            rtabort!("native Dunit thread join failed: {e}");
        }
    }
}
impl Drop for Thread {
    fn drop(&mut self) {
        // Do not continue with a possibly unretired native handle.
        if let Err(e)=unsafe { native::detach(self.id) } {
            rtabort!("native Dunit thread detach failed: {e}");
        }
    }
}
pub fn yield_now() {
    if let Err(e)=native::yield_now() {
        panic!("native Dunit thread yield: {}",io::Error::from_raw_os_error(e));
    }
}
pub fn sleep(dur: Duration) {
    if let Err(e)=dunit_time::sleep_for(dur) {
        panic!("native Dunit thread sleep: {}",io::Error::from_raw_os_error(e));
    }
}
