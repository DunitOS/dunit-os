//! Native session-v1 interpreter policy. This is separate from application
//! execution and from the static bootstrap image, which has no interpreter.
use alloc::vec::Vec;

use super::ElfError::{self, UnsupportedDynamicLinking};
use crate::fs::vfs::{self, FileType, InstalledSystemOrigin};

const NATIVE_INTERPRETER: &str = "/system/lib/ld-musl-x86_64.so.1";
pub(super) const MAX_INTERP_BYTES: usize = 8 * 1024 * 1024;

pub(super) fn installed_interpreter_path(path: &str) -> bool {
    path == NATIVE_INTERPRETER
}

pub(super) fn read_installed_interpreter(
    path: &str,
    pin_system: impl FnOnce() -> vfs::Result<InstalledSystemOrigin>,
) -> Result<Vec<u8>, ElfError> {
    if !installed_interpreter_path(path) {
        return Err(UnsupportedDynamicLinking);
    }

    // The returned origin owns its backend independently of the namespace
    // guard. A missing System or file is an error, never a VFS fallback.
    let system = pin_system().map_err(|_| UnsupportedDynamicLinking)?;
    let relative_path = &NATIVE_INTERPRETER[1..];
    let file = system.open_file(relative_path).map_err(|_| UnsupportedDynamicLinking)?;
    let stat = file.stat().map_err(|_| UnsupportedDynamicLinking)?;
    if stat.file_type != FileType::File || stat.size == 0 || stat.size > MAX_INTERP_BYTES {
        return Err(UnsupportedDynamicLinking);
    }

    let mut image = Vec::new();
    image.try_reserve_exact(stat.size).map_err(|_| UnsupportedDynamicLinking)?;
    image.resize(stat.size, 0);
    let mut read = 0;
    while read < image.len() {
        let count = file.read(&mut image[read..]).map_err(|_| UnsupportedDynamicLinking)?;
        if count == 0 || count > image.len() - read {
            return Err(UnsupportedDynamicLinking);
        }
        read += count;
    }
    if file.read(&mut [0]).map_err(|_| UnsupportedDynamicLinking)? != 0 {
        return Err(UnsupportedDynamicLinking);
    }
    Ok(image)
}
