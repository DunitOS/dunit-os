//! Stream helpers preserve partial transfers and buffered input between lines.
use crate::{error::checked, Error, Result};
use alloc::{string::String, vec::Vec};
use core::fmt;
// Deliberately bounded transfers, below the native per-call user-copy limit.
// Larger logical reads/writes are completed by Read/Write's existing loops.
pub(crate) const TRANSFER_CHUNK: usize = 4096;

fn bounded_count(count: usize, capacity: usize) -> Result<usize> {
    if count > capacity { Err(Error(libdunit::EIO)) } else { Ok(count) }
}

/// The transfer bound is the slice actually passed to the native call, not
/// the caller's possibly larger requested slice.
pub(crate) fn checked_transfer(value: isize, capacity: usize) -> Result<usize> {
    bounded_count(checked(value)?, capacity)
}

pub trait Read {
    fn read(&mut self, output: &mut [u8]) -> Result<usize>;
    /// Premature EOF is EIO; partial data already read remains in output.
    fn read_exact(&mut self, mut output: &mut [u8]) -> Result<()> {
        while !output.is_empty() {
            let count = self.read(output)?;
            if count == 0 || count > output.len() {
                return Err(Error(libdunit::EIO));
            }
            output = &mut output[count..];
        }
        Ok(())
    }
    fn read_to_end(&mut self, output: &mut Vec<u8>) -> Result<usize> {
        let start = output.len();
        let mut chunk = [0; TRANSFER_CHUNK];
        loop {
            let count = self.read(&mut chunk)?;
            if count > chunk.len() {
                return Err(Error(libdunit::EIO));
            }
            if count == 0 {
                return Ok(output.len() - start);
            }
            output.extend_from_slice(&chunk[..count]);
        }
    }
}
pub trait Write {
    fn write(&mut self, bytes: &[u8]) -> Result<usize>;
    /// A zero-length write before completion is EIO, never silent success.
    fn write_all(&mut self, mut bytes: &[u8]) -> Result<()> {
        while !bytes.is_empty() {
            let count = self.write(bytes)?;
            if count == 0 || count > bytes.len() {
                return Err(Error(libdunit::EIO));
            }
            bytes = &bytes[count..];
        }
        Ok(())
    }
    fn write_fmt(&mut self, arguments: fmt::Arguments<'_>) -> Result<()> {
        struct Adapter<'a, W: Write + ?Sized> {
            writer: &'a mut W,
            error: Option<Error>,
        }
        impl<W: Write + ?Sized> fmt::Write for Adapter<'_, W> {
            fn write_str(&mut self, text: &str) -> fmt::Result {
                self.writer.write_all(text.as_bytes()).map_err(|error| {
                    self.error = Some(error);
                    fmt::Error
                })
            }
        }
        let mut adapter = Adapter {
            writer: self,
            error: None,
        };
        fmt::write(&mut adapter, arguments)
            .map_err(|_| adapter.error.unwrap_or(Error(libdunit::EIO)))
    }
}

/// Stateful line reader. Multiple lines from a single read are never discarded.
pub struct BufReader<R> {
    inner: R,
    buffer: [u8; 1024],
    position: usize,
    length: usize,
}
impl<R: Read> BufReader<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            buffer: [0; 1024],
            position: 0,
            length: 0,
        }
    }
    /// Return a line without LF, or None at clean EOF. Invalid UTF-8 is EINVAL.
    pub fn read_line(&mut self) -> Result<Option<String>> {
        let mut bytes = Vec::new();
        loop {
            if self.position == self.length {
                // Publish a refill only after validating the returned count.
                // On an error the old buffer remains exhausted, so a retry
                // never treats an invalid count as readable data.
                let length = bounded_count(self.inner.read(&mut self.buffer)?, self.buffer.len())?;
                self.length = length;
                self.position = 0;
                if self.length == 0 {
                    return if bytes.is_empty() {
                        Ok(None)
                    } else {
                        String::from_utf8(bytes)
                            .map(Some)
                            .map_err(|_| Error(libdunit::EINVAL))
                    };
                }
            }
            let rest = &self.buffer[self.position..self.length];
            if let Some(end) = rest.iter().position(|byte| *byte == b'\n') {
                bytes.extend_from_slice(&rest[..end]);
                self.position += end + 1;
                return String::from_utf8(bytes)
                    .map(Some)
                    .map_err(|_| Error(libdunit::EINVAL));
            }
            bytes.extend_from_slice(rest);
            self.position = self.length;
        }
    }
}
impl<R: Read> Read for BufReader<R> {
    fn read(&mut self, output: &mut [u8]) -> Result<usize> {
        if self.position < self.length {
            let count = output.len().min(self.length - self.position);
            output[..count].copy_from_slice(&self.buffer[self.position..self.position + count]);
            self.position += count;
            Ok(count)
        } else {
            bounded_count(self.inner.read(output)?, output.len())
        }
    }
}

pub struct Stdin;
pub struct Stdout;
pub struct Stderr;
pub fn stdin() -> Stdin {
    Stdin
}
pub fn stdout() -> Stdout {
    Stdout
}
pub fn stderr() -> Stderr {
    Stderr
}
fn wait_ready(fd: u32, requested: u32) -> Result<()> {
    use libdunit::wait_set::*;
    let mut result = [Event::default()];
    wait(
        &[Interest::descriptor(fd, requested, 0)],
        &mut result,
        INFINITE,
    )
    .map_err(Error)?;
    Ok(())
}
impl Stdin {
    /// Read currently available bytes without waiting or prefetching. EAGAIN
    /// means no input yet; zero means EOF. Useful while bridging another stream.
    pub fn try_read(&mut self, output: &mut [u8]) -> Result<usize> {
        self.try_read_with(output, |bytes| libdunit::read(0, bytes))
    }
    fn try_read_with(
        &mut self,
        output: &mut [u8],
        read: impl FnOnce(&mut [u8]) -> isize,
    ) -> Result<usize> {
        let count = output.len().min(TRANSFER_CHUNK);
        checked_transfer(read(&mut output[..count]), count)
    }
}
impl Read for Stdin {
    fn read(&mut self, output: &mut [u8]) -> Result<usize> {
        loop {
            match self.try_read(output) {
                Err(Error(libdunit::EAGAIN)) => wait_ready(0, libdunit::wait_set::READ)?,
                result => return result,
            }
        }
    }
}
fn write_stream(fd: u32, bytes: &[u8]) -> Result<usize> {
    let count = bytes.len().min(TRANSFER_CHUNK);
    loop {
        let result = libdunit::write(fd as usize, &bytes[..count]);
        if result != libdunit::EAGAIN {
            return checked_transfer(result, count);
        }
        wait_ready(fd, libdunit::wait_set::WRITE)?;
    }
}
impl Write for Stdout {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        write_stream(1, bytes)
    }
}
impl Write for Stderr {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        write_stream(2, bytes)
    }
}
pub fn print(arguments: fmt::Arguments<'_>) -> Result<()> {
    // Keep a short formatted record in one native write. Console routing
    // prefixes each write separately; streaming each fmt fragment splits logs.
    stdout().write_all(alloc::fmt::format(arguments).as_bytes())
}

#[cfg(test)]
mod stdin_tests {
    use super::*;

    #[test]
    fn nonblocking_stdin_preserves_status_and_does_not_prefetch_child_input() {
        let mut stdin = stdin();
        let mut byte = [0];
        let mut queued = b"\nchild input".iter().copied();
        let count = stdin
            .try_read_with(&mut byte, |output| {
                for slot in output.iter_mut() {
                    *slot = queued.next().unwrap();
                }
                output.len() as isize
            })
            .unwrap();
        assert_eq!(count, 1);
        assert_eq!(byte, [b'\n']);
        assert_eq!(queued.collect::<Vec<_>>(), b"child input");
        assert_eq!(
            stdin.try_read_with(&mut byte, |_| libdunit::EAGAIN),
            Err(Error(libdunit::EAGAIN))
        );
        assert_eq!(stdin.try_read_with(&mut byte, |_| 0), Ok(0));
        assert_eq!(
            stdin.try_read_with(&mut byte, |_| libdunit::EBADF),
            Err(Error(libdunit::EBADF))
        );
        let mut large = [0; TRANSFER_CHUNK + 1];
        assert_eq!(
            stdin.try_read_with(&mut large, |output| output.len() as isize),
            Ok(TRANSFER_CHUNK)
        );
        assert_eq!(
            stdin.try_read_with(&mut large, |output| output.len() as isize + 1),
            Err(Error(libdunit::EIO))
        );
    }
}

#[cfg(test)]
mod transfer_tests {
    use super::*;

    struct Refill { call: usize }
    impl Read for Refill {
        fn read(&mut self, output: &mut [u8]) -> Result<usize> {
            let call = self.call;
            self.call += 1;
            match call {
                0 => { output[..4].copy_from_slice(b"one\n"); Ok(4) }
                1 => Ok(output.len() + 1),
                2 => { output[..8].copy_from_slice(b"two\nraw!"); Ok(8) }
                3 => Ok(output.len() + 1),
                4 => { output[..5].copy_from_slice(b"last\n"); Ok(5) }
                _ => Ok(0),
            }
        }
    }
    #[test]
    fn retry_after_invalid_refill_never_publishes_invalid_extent() {
        let mut reader = BufReader::new(Refill { call: 0 });
        assert_eq!(reader.read_line().unwrap().as_deref(), Some("one"));
        assert_eq!(reader.read_line(), Err(Error(libdunit::EIO)));
        assert_eq!(reader.position, reader.length);
        assert_eq!(reader.read_line().unwrap().as_deref(), Some("two"));
        let mut raw = [0; 4];
        assert_eq!(reader.read(&mut raw), Ok(4));
        assert_eq!(&raw, b"raw!");
        assert_eq!(reader.read(&mut raw), Err(Error(libdunit::EIO)));
        assert_eq!(reader.read_line().unwrap().as_deref(), Some("last"));
        assert_eq!(reader.read_line(), Ok(None));
    }

    #[test]
    fn transfer_count_rejects_overreport_and_preserves_native_errors() {
        assert_eq!(checked_transfer(libdunit::EAGAIN, TRANSFER_CHUNK), Err(Error(libdunit::EAGAIN)));
        assert_eq!(checked_transfer(libdunit::EBADF, TRANSFER_CHUNK), Err(Error(libdunit::EBADF)));
        assert_eq!(checked_transfer(0, 0), Ok(0));
        assert_eq!(checked_transfer(1, 0), Err(Error(libdunit::EIO)));
        assert_eq!(checked_transfer(7, 8), Ok(7));
        assert_eq!(checked_transfer(8, 8), Ok(8));
        assert_eq!(checked_transfer(9, 8), Err(Error(libdunit::EIO)));
    }
}
