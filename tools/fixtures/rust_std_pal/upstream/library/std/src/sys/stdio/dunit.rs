use crate::io;
use crate::sys::pal::dunit_abi;
pub struct Stdin;
pub struct Stdout;
pub struct Stderr;
impl Stdin { pub const fn new() -> Self { Self } }
impl Stdout { pub const fn new() -> Self { Self } }
impl Stderr { pub const fn new() -> Self { Self } }
impl io::Read for Stdin {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        dunit_abi::read_fd(0, buf).map_err(io::Error::from_raw_os_error)
    }
}
impl io::Write for Stdout {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        dunit_abi::write_fd(1, buf).map_err(io::Error::from_raw_os_error)
    }
    // Raw descriptor writes have no userspace buffering.
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}
impl io::Write for Stderr {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        dunit_abi::write_fd(2, buf).map_err(io::Error::from_raw_os_error)
    }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}
pub const STDIN_BUF_SIZE: usize = crate::sys::io::DEFAULT_BUF_SIZE;
pub fn is_ebadf(_err: &io::Error) -> bool {
    // Do not swallow EBADF as normal success in public stdio.
    false
}
pub fn panic_output() -> Option<impl io::Write> { Some(Stderr::new()) }
