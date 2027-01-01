//! Narrow x86_64 Dunit userspace musl bindings.
//! This is not the Linux ABI. Only bindings checked against Dunit's SDK
//! and backed by its native archive are exported in this initial port.
use crate::{c_char, c_int, c_long, c_uint, c_void};
use core::prelude::v1::{Clone, Copy, Option, derive};
use core::fmt::Debug;
use core::mem::{align_of, size_of};
use core::assert;

#[cfg(not(all(target_arch = "x86_64", target_pointer_width = "64", target_env = "musl")))]
core::compile_error!("Dunit libc currently supports the x86_64 musl ABI only");

pub type size_t = usize;
pub type ssize_t = isize;
pub type time_t = i64;
pub type clockid_t = c_int;
pub type pthread_key_t = c_uint;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct timespec {
    pub tv_sec: time_t,
    pub tv_nsec: c_long,
}

const _: () = {
    assert!(size_of::<c_char>() == 1 && c_char::MIN < 0);
    assert!(size_of::<c_int>() == 4 && size_of::<c_uint>() == 4);
    assert!(size_of::<c_long>() == 8);
    assert!(size_of::<size_t>() == 8 && size_of::<ssize_t>() == 8);
    assert!(size_of::<time_t>() == 8);
    assert!(size_of::<clockid_t>() == 4 && size_of::<pthread_key_t>() == 4);
    assert!(size_of::<timespec>() == 16 && align_of::<timespec>() == 8);
    assert!(core::mem::offset_of!(timespec, tv_sec) == 0 && core::mem::offset_of!(timespec, tv_nsec) == 8);
};

pub const EPERM: c_int = 1;
pub const ENOENT: c_int = 2;
pub const EINTR: c_int = 4;
pub const EIO: c_int = 5;
pub const EBADF: c_int = 9;
pub const EAGAIN: c_int = 11;
pub const EWOULDBLOCK: c_int = EAGAIN;
pub const ENOMEM: c_int = 12;
pub const EACCES: c_int = 13;
pub const EBUSY: c_int = 16;
pub const EINVAL: c_int = 22;
pub const ERANGE: c_int = 34;
pub const ENOSYS: c_int = 38;
pub const EOPNOTSUPP: c_int = 95;
pub const ENOTSUP: c_int = EOPNOTSUPP;
pub const ETIMEDOUT: c_int = 110;
pub const CLOCK_REALTIME: clockid_t = 0;
pub const CLOCK_MONOTONIC: clockid_t = 1;
pub const EXIT_SUCCESS: c_int = 0;
pub const EXIT_FAILURE: c_int = 1;

// No libc link directive: Dunit's native CRT/SDK linker owns libc selection.
// These are C library entry points, not Linux syscall numbers.
unsafe extern "C" {
    pub fn __errno_location() -> *mut c_int;
    pub fn read(fd: c_int, buf: *mut c_void, count: size_t) -> ssize_t;
    pub fn write(fd: c_int, buf: *const c_void, count: size_t) -> ssize_t;
    pub fn close(fd: c_int) -> c_int;
    pub fn strerror_r(errnum: c_int, buf: *mut c_char, buflen: size_t) -> c_int;
    pub fn malloc(size: size_t) -> *mut c_void;
    pub fn calloc(nmemb: size_t, size: size_t) -> *mut c_void;
    pub fn realloc(ptr: *mut c_void, size: size_t) -> *mut c_void;
    pub fn free(ptr: *mut c_void);
    pub fn posix_memalign(out: *mut *mut c_void, align: size_t, size: size_t) -> c_int;
    pub fn clock_gettime(id: clockid_t, ts: *mut timespec) -> c_int;
    pub fn nanosleep(req: *const timespec, rem: *mut timespec) -> c_int;
    pub fn getrandom(buf: *mut c_void, buflen: size_t, flags: c_uint) -> ssize_t;
    pub fn exit(status: c_int) -> !;
    pub fn abort() -> !;
    pub fn getenv(name: *const c_char) -> *mut c_char;
    pub fn strlen(s: *const c_char) -> size_t;
    pub fn pthread_key_create(
        key: *mut pthread_key_t,
        destructor: Option<unsafe extern "C" fn(*mut c_void)>,
    ) -> c_int;
    pub fn pthread_key_delete(key: pthread_key_t) -> c_int;
    pub fn pthread_getspecific(key: pthread_key_t) -> *mut c_void;
    pub fn pthread_setspecific(key: pthread_key_t, value: *const c_void) -> c_int;
}
