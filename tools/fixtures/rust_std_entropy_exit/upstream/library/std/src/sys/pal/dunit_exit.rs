//! Actual native musl process termination, including libc exit cleanup.
use core::ffi::c_int;
unsafe extern "C" { #[link_name = "exit"] fn native_exit(code:c_int)->!; }
#[inline] pub fn exit(code:i32)->! {unsafe {native_exit(code)}}
