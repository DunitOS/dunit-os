use crate::{fmt, io};
use crate::sys::pal::dunit_abi;
pub use dunit_abi::{errno, set_errno};
#[inline]
pub fn is_interrupted(code: i32) -> bool { code == dunit_abi::EINTR }
// Values from exact Dunit musl bits/errno.h. Native fixture's C compile
// verifies the subset against target headers, never against host errno.h.
pub fn decode_error_kind(code: i32) -> io::ErrorKind {
    use io::ErrorKind::*;
    match code {
        1 | 13 => PermissionDenied,
        2 => NotFound,
        4 => Interrupted,
        5 => InputOutputError,
        7 => ArgumentListTooLong,
        11 => WouldBlock,
        12 => OutOfMemory,
        16 => ResourceBusy,
        17 => AlreadyExists,
        18 => CrossesDevices,
        20 => NotADirectory,
        21 => IsADirectory,
        22 => InvalidInput,
        23 | 24 => TooManyOpenFiles,
        26 => ExecutableFileBusy,
        27 => FileTooLarge,
        28 => StorageFull,
        29 => NotSeekable,
        30 => ReadOnlyFilesystem,
        31 => TooManyLinks,
        32 => BrokenPipe,
        35 => Deadlock,
        36 => InvalidFilename,
        38 => Unsupported,
        39 => DirectoryNotEmpty,
        40 => FilesystemLoop,
        92 | 95 => Unsupported,
        98 => AddrInUse,
        99 => AddrNotAvailable,
        100 => NetworkDown,
        101 => NetworkUnreachable,
        103 => ConnectionAborted,
        104 => ConnectionReset,
        107 => NotConnected,
        110 => TimedOut,
        111 => ConnectionRefused,
        113 => HostUnreachable,
        115 => InProgress,
        116 => StaleNetworkFileHandle,
        122 => QuotaExceeded,
        _ => Uncategorized,
    }
}
pub fn format_error(code: i32, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let mut buf = [0u8; 256];
    match dunit_abi::error_message(code, &mut buf) {
        Ok(n) => match crate::ffi::CStr::from_bytes_with_nul(&buf[..=n]) {
            Ok(text) => write!(f, "{}", text.display()),
            Err(_) => write!(f, "OS error {code}"),
        },
        Err(_) => write!(f, "OS error {code}"),
    }
}
