#![no_std]
#![feature(alloc_error_handler)]
#![allow(unexpected_cfgs, dead_code)]
#[cfg(not(all(target_arch="x86_64", target_os="dunit", target_env="musl")))]
compile_error!("Requires the explicit native Dunit Rust target");
extern crate alloc as alloc_crate;
use core::{alloc::{GlobalAlloc, Layout}, ptr};
#[path="../../rust_std_pal/upstream/library/std/src/sys/alloc/dunit.rs"] mod dunit_alloc;
#[path="../upstream/library/std/src/sys/pal/dunit_startup.rs"] mod dunit_startup;
use dunit_startup::{StartupError, MAX_ITEMS, MAX_ITEM_BYTES};
unsafe extern "C" { fn _exit(status:i32)->!; }
struct System;
unsafe impl GlobalAlloc for System {
    unsafe fn alloc(&self,l:Layout)->*mut u8 { unsafe { dunit_alloc::alloc(l) } }
    unsafe fn dealloc(&self,p:*mut u8,l:Layout) { unsafe { dunit_alloc::dealloc(p,l) } }
    unsafe fn realloc(&self,p:*mut u8,l:Layout,n:usize)->*mut u8 { unsafe { dunit_alloc::realloc(p,l,n) } }
    unsafe fn alloc_zeroed(&self,l:Layout)->*mut u8 { unsafe { dunit_alloc::alloc_zeroed(l) } }
}
#[global_allocator] static ALLOCATOR:System=System;
#[panic_handler] fn panic(_: &core::panic::PanicInfo<'_>)->! { unsafe{ _exit(101) } }
#[alloc_error_handler] fn oom(_:Layout)->! { unsafe{ _exit(102) } }
#[no_mangle]
pub unsafe extern "C" fn rust_startup_test(argc:isize,argv:*const*const u8,envp:*const*const u8)->i32 {
    if dunit_startup::startup().is_some() { return 11; }
    if unsafe { dunit_startup::initialize(argc,argv,envp) }.is_err(){return 12;}
    let s=dunit_startup::startup().unwrap();
    let a=s.args();
    if a.len()!=5 || a[0]!=b"/app/rust_std_startup" || !a[1].is_empty() || a[2]!=b"\xc3\xa9" || a[3]!=[b'x';128] || a[4]!=b"--startup-child" {return 13;}
    let e=s.initial_environment();
    if e.len()!=5 || e[0]!=b"DUNIT_TEST=first=second" || e[1]!=b"DUNIT_RAW=\xe9\x9b\xaa" || e[2]!=b"BROKEN" || !e[3].is_empty() || e[4]!=b"DUNIT_EMPTY=" {return 14;}
    if s.initial_env_value(b"DUNIT_TEST")!=Some(b"first=second") || s.initial_env_value(b"DUNIT_RAW")!=Some(b"\xe9\x9b\xaa") || s.initial_env_value(b"DUNIT_EMPTY")!=Some(b"") || s.initial_env_value(b"BROKEN").is_some() {return 15;}
    if unsafe { dunit_startup::live_getenv(c"DUNIT_RAW") }.as_deref()!=Some(b"\xe9\x9b\xaa") || unsafe { dunit_startup::live_getenv(c"DUNIT_TEST") }.as_deref()!=Some(b"first=second") || unsafe { dunit_startup::live_getenv(c"DUNIT_ABSENT") }.is_some() {return 16;}
    if unsafe { dunit_startup::initialize(argc,argv,envp) }!=Err(StartupError::AlreadyInitialized) {return 17;}
    let mut overlong=[b'x';MAX_ITEM_BYTES+2]; overlong[MAX_ITEM_BYTES+1]=0;
    let badarg=[overlong.as_ptr(),ptr::null()]; let noenv=[ptr::null()];
    if unsafe { dunit_startup::capture(1,badarg.as_ptr(),noenv.as_ptr()) }.err()!=Some(StartupError::TooBig) {return 18;}
    if unsafe { dunit_startup::capture((MAX_ITEMS+1) as isize, ptr::null(), noenv.as_ptr()) }.err()!=Some(StartupError::Invalid) {return 19;}
    let one=[c"x".as_ptr().cast::<u8>(),ptr::null()];
    if unsafe { dunit_startup::capture((MAX_ITEMS+1) as isize,one.as_ptr(),noenv.as_ptr()) }.err()!=Some(StartupError::TooBig){return 20;}
    let mut many=[c"X=Y".as_ptr().cast::<u8>();MAX_ITEMS+2]; many[MAX_ITEMS+1]=ptr::null();
    if unsafe{dunit_startup::capture(1,one.as_ptr(),many.as_ptr())}.err()!=Some(StartupError::TooBig){return 21;}
    // Kernel SpawnArgs is UTF-8-only today; a trusted local pointer fixture
    // separately demonstrates the PAL representation itself is lossless.
    let raw_arg=[0xffu8,0xfe,0]; let raw_env=b"RAW=\xff\xfe\0";
    let raw_argv=[raw_arg.as_ptr(),ptr::null()]; let raw_envp=[raw_env.as_ptr(),ptr::null()];
    let raw=unsafe{dunit_startup::capture(1,raw_argv.as_ptr(),raw_envp.as_ptr())}.unwrap();
    if raw.args()[0]!=b"\xff\xfe" || raw.initial_env_value(b"RAW")!=Some(b"\xff\xfe"){return 24;}
    0
}
#[no_mangle]
pub unsafe extern "C" fn rust_startup_after_mutation()->i32 {
    let s=dunit_startup::startup().unwrap();
    if s.args()[2]!=b"\xc3\xa9" || s.initial_env_value(b"DUNIT_TEST")!=Some(b"first=second") || s.initial_env_value(b"DUNIT_RAW")!=Some(b"\xe9\x9b\xaa") {return 22;}
    if unsafe{dunit_startup::live_getenv(c"DUNIT_TEST")}.as_deref()!=Some(b"changed") || unsafe{dunit_startup::live_getenv(c"DUNIT_RAW")}.is_some() || unsafe{dunit_startup::live_getenv(c"DUNIT_EMPTY")}.as_deref()!=Some(b"") || unsafe{dunit_startup::live_getenv(c"DUNIT_LOCAL_RAW")}.as_deref()!=Some(b"\xff\xfe"){return 23;}
    0
}
