#![no_std]
#![allow(unexpected_cfgs, dead_code)]
#[cfg(not(all(target_arch = "x86_64", target_os = "dunit", target_env = "musl")))]
compile_error!("Requires the explicit native Dunit Rust target");
#[path = "../../rust_std_pal/upstream/library/std/src/sys/pal/dunit_abi.rs"]
mod dunit_abi;
#[path = "../upstream/library/std/src/sys/pal/dunit_threads.rs"]
mod threads;
use core::{ffi::c_void, ptr, sync::atomic::{AtomicU32,AtomicUsize,Ordering}};
use threads::{Condvar,Mutex};
unsafe extern "C" { fn _exit(status: i32) -> !; }
#[panic_handler] fn panic(_: &core::panic::PanicInfo<'_>) -> ! { unsafe { _exit(101) } }
static MU: Mutex=Mutex::new();
static CV: Condvar=Condvar::new();
static READY:AtomicU32=AtomicU32::new(0);
static GO:AtomicU32=AtomicU32::new(0);
static WAITING:AtomicU32=AtomicU32::new(0);
static ERR:AtomicU32=AtomicU32::new(0);
static DROPPED:AtomicU32=AtomicU32::new(0);
static KEY:AtomicU32=AtomicU32::new(0);
static MAIN_ID:AtomicUsize=AtomicUsize::new(0);
const EBUSY:i32=16;
unsafe extern "C" fn destructor(value:*mut c_void) {
    match value.addr() {
        33 => {
            DROPPED.fetch_add(1,Ordering::SeqCst);
            // Real musl destructor passes must re-run a key set during a destructor.
            if unsafe { threads::set_key(KEY.load(Ordering::SeqCst),ptr::without_provenance_mut(34)) }.is_err() {
                ERR.store(1,Ordering::SeqCst);
            }
        }
        34 => { DROPPED.fetch_add(1,Ordering::SeqCst); }
        _ => { ERR.store(1,Ordering::SeqCst); }
    }
}
extern "C" fn worker(arg:*mut c_void) -> *mut c_void {
    fn run(arg:*mut c_void)->Result<(),u32>{
        if arg.addr()!=17 || threads::current().addr()==MAIN_ID.load(Ordering::SeqCst) { return Err(1); }
        let key=KEY.load(Ordering::SeqCst);
        unsafe {
            if !threads::get_key(key).is_null() { return Err(2); }
            threads::set_key(key,ptr::without_provenance_mut(33)).map_err(|_|3u32)?;
            if threads::get_key(key).addr()!=33 { return Err(4); }
            // Parent holds lock until worker publishes that it saw contention.
            if MU.try_lock()!=Err(EBUSY) { return Err(5); }
            READY.store(1,Ordering::SeqCst);
            MU.lock().map_err(|_|6u32)?;
            WAITING.store(1,Ordering::SeqCst);
            CV.signal().map_err(|_|7u32)?;
            while GO.load(Ordering::SeqCst)==0 { CV.wait(&MU).map_err(|_|8u32)?; }
            MU.unlock().map_err(|_|9u32)?;
        }
        Ok(())
    }
    if let Err(code)=run(arg) { ERR.store(code,Ordering::SeqCst); READY.store(1,Ordering::SeqCst); }
    ptr::without_provenance_mut(91)
}
#[no_mangle]
pub extern "C" fn rust_threads_witness()->i32 {
    let main_id=threads::current().addr();
    if main_id==0{return 10}
    MAIN_ID.store(main_id,Ordering::SeqCst);
    let key=match threads::create_key(Some(destructor)){Ok(k)=>k,Err(_)=>return 11};
    KEY.store(key,Ordering::SeqCst);
    unsafe {
        if threads::set_key(key,ptr::without_provenance_mut(27)).is_err(){return 12}
        if MU.lock().is_err(){return 13}
        // Actual attr refusal must happen before any callback starts.
        if threads::spawn(1,worker,ptr::without_provenance_mut(17))!=Err(22){return 14}
        let id=match threads::spawn(2*1024*1024,worker,ptr::without_provenance_mut(17)){Ok(id)=>id,Err(_)=>return 15};
        if threads::yield_now().is_err(){return 16}
        while READY.load(Ordering::SeqCst)==0 { if threads::yield_now().is_err(){return 16} }
        if MU.unlock().is_err(){return 17}
        if ERR.load(Ordering::SeqCst)!=0{return 30+ERR.load(Ordering::SeqCst) as i32}
        if MU.lock().is_err(){return 18}
        while WAITING.load(Ordering::SeqCst)==0 { if CV.wait(&MU).is_err(){return 19} }
        GO.store(1,Ordering::SeqCst);
        if CV.broadcast().is_err()||MU.unlock().is_err(){return 20}
        let v=match threads::join(id){Ok(v)=>v,Err(_)=>return 21};
        if v.addr()!=91||ERR.load(Ordering::SeqCst)!=0{return 22}
        if DROPPED.load(Ordering::SeqCst)!=2||threads::get_key(key).addr()!=27{return 23}
        if threads::set_key(key,ptr::null_mut()).is_err()||threads::delete_key(key).is_err(){return 24}
    }
    0
}
