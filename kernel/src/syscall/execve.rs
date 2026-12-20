use super::*;
use crate::{elf, fs::vfs, process::{ExecError, ExecStart}};

const MAX_PATH: usize = 255;
const MAX_FILE: usize = 8 * 1024 * 1024;

fn exec_errno(error: ExecError) -> i64 {
    match error {
        ExecError::Busy => EBUSY,
        ExecError::Authority => EPERM,
        ExecError::Unsupported => EOPNOTSUPP,
        ExecError::NoMemory => ENOMEM,
        ExecError::Vfs(error) => vfs_error_to_errno(error),
    }
}

fn args_errno(error: execve_args::Error) -> i64 {
    match error {
        execve_args::Error::TooBig => E2BIG,
        execve_args::Error::Invalid => EINVAL,
    }
}

fn image_errno(error: elf::ElfError) -> i64 {
    match error {
        elf::ElfError::OutOfMemory => ENOMEM,
        elf::ElfError::UnsupportedDynamicLinking => EOPNOTSUPP,
        elf::ElfError::InvalidMagic | elf::ElfError::InvalidClass | elf::ElfError::InvalidArchitecture
        | elf::ElfError::InvalidType | elf::ElfError::InvalidProgramHeader
        | elf::ElfError::TooManyProgramHeaders => ENOEXEC,
    }
}

fn prepare_and_commit(
    path: *const u8, path_len: usize, strings: *const u8, len: usize, argc: usize, envc: usize,
) -> Result<(), i64> {
    execve_args::check_shape(len, argc, envc).map_err(args_errno)?;
    if path_len == 0 { return Err(EINVAL); }
    let caller = ExecStart::new().map_err(exec_errno)?;
    let path = copy_string_from_user_len(path, path_len, MAX_PATH)?;
    let bytes = copy_buffer_from_user(strings, len)?;
    let args = execve_args::Args::parse(&bytes, argc, envc).map_err(args_errno)?;
    let (path, file) = vfs::read_exec_image(caller.cwd(), &path, MAX_FILE).map_err(vfs_error_to_errno)?;
    let next = elf::prepare_exec(&file, args.argv(), args.envp()).map_err(image_errno)?;
    drop(file);
    drop(bytes);
    caller.commit(path, next).map_err(exec_errno)
}

pub(super) fn run(
    path: *const u8, path_len: usize, strings: *const u8, len: usize, argc: usize, envc: usize,
) -> i64 {
    match prepare_and_commit(path, path_len, strings, len, argc, envc) {
        Ok(()) => USER_CONTEXT_RETURN_MAGIC,
        Err(error) => error,
    }
}
