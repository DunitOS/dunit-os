//! Raw Dunit musl C ABI; all calls correspond to the Dunit SDK headers.
use core::ffi::{c_char, c_int};
unsafe extern "C" {
    fn __errno_location() -> *mut c_int;
    fn read(fd: c_int, data: *mut u8, len: usize) -> isize;
    fn write(fd: c_int, data: *const u8, len: usize) -> isize;
    fn strerror_r(errno: c_int, buf: *mut c_char, len: usize) -> c_int;
}
pub const EINTR: i32 = 4;
pub const EIO: i32 = 5;
pub const EBADF: i32 = 9;
#[inline]
pub fn errno() -> i32 {
    unsafe { *__errno_location() }
}
#[inline]
pub fn set_errno(code: i32) {
    unsafe { *__errno_location() = code };
}
#[inline]
fn result(n: isize, len: usize) -> Result<usize, i32> {
    if n < 0 {
        let e = errno();
        Err(if e == 0 { EIO } else { e })
    } else if n as usize > len {
        Err(EIO)
    } else {
        Ok(n as usize)
    }
}
pub fn read_fd(fd: i32, buf: &mut [u8]) -> Result<usize, i32> {
    let n = unsafe { read(fd, buf.as_mut_ptr(), buf.len()) };
    result(n, buf.len())
}
pub fn write_fd(fd: i32, buf: &[u8]) -> Result<usize, i32> {
    let n = unsafe { write(fd, buf.as_ptr(), buf.len()) };
    result(n, buf.len())
}
/// Return actual error text from musl; no guessed or synthesized success.
pub fn error_message(code: i32, buf: &mut [u8]) -> Result<usize, i32> {
    if buf.is_empty() { return Err(EIO); }
    let rc = unsafe { strerror_r(code, buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 { return Err(if rc > 0 { rc } else { errno() }); }
    buf.iter().position(|&b| b == 0).ok_or(EIO)
}
