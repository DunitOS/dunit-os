mod display;
pub use display::FbInfo;
use display::{sys_get_framebuffer, sys_get_terminal_cursor, sys_draw_pixel,
    sys_draw_rect, sys_fb_present, sys_set_video_mode,
    sys_display_set_cursor, sys_display_move_cursor, sys_display_present_shared};
pub(crate) mod native_fd;
mod packet;
pub(crate) mod net_socket;
mod pointer_input;
mod file_cap;
#[cfg(feature = "boot-smoke-tests")]
mod irq_probe;
mod attached_ipc;
pub(crate) mod wait_set;
mod terminal_ioctl;
mod spawn_actions;
mod signal;
use crate::command::read_vfs_file;
use alloc::string::String;
use alloc::vec::Vec;
#[cfg(feature = "boot-smoke-tests")]
use core::cell::UnsafeCell;
#[cfg(feature = "boot-smoke-tests")]
use core::sync::atomic::AtomicBool;
#[cfg(feature = "boot-smoke-tests")]
use core::sync::atomic::Ordering;

#[repr(u64)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syscall {
    Exit = 0,
    Fork = 1,
    Exec = 2,
    Read = 3,
    Write = 4,
    Open = 5,
    Close = 6,
    Mmap = 7,
    SendMessage = 8,
    ReceiveMessage = 9,
    GetFramebuffer = 10,
    DrawPixel = 11,
    DrawRect = 12,
    GetKey = 13,
    GetMousePos = 14,
    SpawnProcess = 15,
    WaitProcess = 16,
    GetPid = 17,
    KillProcess = 18,
    Sleep = 19,
    DebugLog = 20,
    #[cfg(feature = "boot-smoke-tests")]
    SmokeDone = 21,
    GetCwd = 22,
    Chdir = 23,
    Yield = 24,
    GetTerminalCursor = 25,
    GetSystemStats = 26,
    Readdir = 27,
    Stat = 28,
    ThreadCreate = 29,
    ThreadJoin = 30,
    ThreadExit = 31,
    GetTid = 32,
    WaitEvent = 33,
    Munmap = 34,
    Mprotect = 35,
    SharedVmCreate = 36,
    SharedVmMap = 37,
    SharedVmClose = 38,
    SetThreadPointer = 39,
    GetThreadPointer = 40,
    FutexWait = 41,
    FutexWake = 42,
    HandleCreateMemory = 43,
    HandleCreateEndpoint = 44,
    HandleRead = 45,
    HandleWrite = 46,
    HandleMap = 47,
    HandleDup = 48,
    HandleRights = 49,
    HandleClose = 50,
    HandleSignal = 51,
    HandleTakeSignals = 52,
    HandleDisplayAcquire = 53,
    HandleTransfer = 54,
    HandleInputAcquire = 55,
    HandleCreateShared = 56,
    FbPresent = 57,
    HandleSharedLen = 58,
    ReceiveMessageFrom = 59,
    GetMouseState = 60,
    PtyCreate = 61,
    PtySpawn = 62,
    PtyRead = 63,
    PtyWrite = 64,
    PtyClose = 65,
    GetChar = 66,
    GetKeyEvent = 67,
    Unlink = 68,
    Rename = 69,
    Mkdir = 70,
    SetVideoMode = 71,
    Fsync = 72,
    Fsck = 73,
    AbiQuery = 74,
    SetTidAddress = 75,
    ClockGetTime = 76,
    Rmdir = 77,
    TerminalDiag = 78,
    SpawnArgs = 79,
    Seek = 80,
    Fstat = 81,
    Dup = 82,
    Pipe = 83,
    Truncate = 84,
    Fcntl = 86,
    Poll = 87,
    Ioctl = 88,
    WaitSetWait = 89,
    ReadPointerEvent = 90,
    FileCapOpen = 91,
    FileCapOp = 92,
    IpcSendHandle = 93,
    IpcReceiveHandle = 94,
    NetDeviceGrant = 95,
    NetQueueOpen = 96,
    NetServiceRegister = 97,
    NetConnectGrant = 98,
    NetSocketOpen = 99,
    NetSocketOp = 100,
    GetRandom = 101,
    SigAction = 102,
    SigProcMask = 103,
    SigReturn = 104,
    SigKill = 105,
    SigThreadKill = 106,
    SigAltStack = 107,
    SigPending = 108,
    SigSuspend = 109,
    IpcSendFd = 110,
    IpcReceiveFd = 111,
    WaitSetCreate = 112,
    WaitSetCtl = 113,
    WaitSetPoll = 114,
    DisplaySetCursor = 115,
    DisplayMoveCursor = 116,
    DisplayPresentShared = 117,
    Execve = 118,
}

impl Syscall {
    pub fn from_u64(value: u64) -> Option<Self> {
        match value {
            0 => Some(Syscall::Exit),
            1 => Some(Syscall::Fork),
            2 => Some(Syscall::Exec),
            3 => Some(Syscall::Read),
            4 => Some(Syscall::Write),
            5 => Some(Syscall::Open),
            6 => Some(Syscall::Close),
            7 => Some(Syscall::Mmap),
            8 => Some(Syscall::SendMessage),
            9 => Some(Syscall::ReceiveMessage),
            10 => Some(Syscall::GetFramebuffer),
            11 => Some(Syscall::DrawPixel),
            12 => Some(Syscall::DrawRect),
            13 => Some(Syscall::GetKey),
            14 => Some(Syscall::GetMousePos),
            15 => Some(Syscall::SpawnProcess),
            16 => Some(Syscall::WaitProcess),
            17 => Some(Syscall::GetPid),
            18 => Some(Syscall::KillProcess),
            19 => Some(Syscall::Sleep),
            20 => Some(Syscall::DebugLog),
            #[cfg(feature = "boot-smoke-tests")]
            21 => Some(Syscall::SmokeDone),
            22 => Some(Syscall::GetCwd),
            23 => Some(Syscall::Chdir),
            24 => Some(Syscall::Yield),
            25 => Some(Syscall::GetTerminalCursor),
            26 => Some(Syscall::GetSystemStats),
            27 => Some(Syscall::Readdir),
            28 => Some(Syscall::Stat),
            29 => Some(Syscall::ThreadCreate),
            30 => Some(Syscall::ThreadJoin),
            31 => Some(Syscall::ThreadExit),
            32 => Some(Syscall::GetTid),
            33 => Some(Syscall::WaitEvent),
            34 => Some(Syscall::Munmap),
            35 => Some(Syscall::Mprotect),
            36 => Some(Syscall::SharedVmCreate),
            37 => Some(Syscall::SharedVmMap),
            38 => Some(Syscall::SharedVmClose),
            39 => Some(Syscall::SetThreadPointer),
            40 => Some(Syscall::GetThreadPointer),
            41 => Some(Syscall::FutexWait),
            42 => Some(Syscall::FutexWake),
            43 => Some(Syscall::HandleCreateMemory),
            44 => Some(Syscall::HandleCreateEndpoint),
            45 => Some(Syscall::HandleRead),
            46 => Some(Syscall::HandleWrite),
            47 => Some(Syscall::HandleMap),
            48 => Some(Syscall::HandleDup),
            49 => Some(Syscall::HandleRights),
            50 => Some(Syscall::HandleClose),
            51 => Some(Syscall::HandleSignal),
            52 => Some(Syscall::HandleTakeSignals),
            53 => Some(Syscall::HandleDisplayAcquire),
            54 => Some(Syscall::HandleTransfer),
            55 => Some(Syscall::HandleInputAcquire),
            56 => Some(Syscall::HandleCreateShared),
            57 => Some(Syscall::FbPresent),
            58 => Some(Syscall::HandleSharedLen),
            59 => Some(Syscall::ReceiveMessageFrom),
            60 => Some(Syscall::GetMouseState),
            61 => Some(Syscall::PtyCreate),
            62 => Some(Syscall::PtySpawn),
            63 => Some(Syscall::PtyRead),
            64 => Some(Syscall::PtyWrite),
            65 => Some(Syscall::PtyClose),
            66 => Some(Syscall::GetChar),
            67 => Some(Syscall::GetKeyEvent),
            68 => Some(Syscall::Unlink),
            69 => Some(Syscall::Rename),
            70 => Some(Syscall::Mkdir),
            71 => Some(Syscall::SetVideoMode),
            72 => Some(Syscall::Fsync),
            73 => Some(Syscall::Fsck),
            74 => Some(Syscall::AbiQuery),
            75 => Some(Syscall::SetTidAddress),
            76 => Some(Syscall::ClockGetTime),
            77 => Some(Syscall::Rmdir),
            78 => Some(Syscall::TerminalDiag),
            79 => Some(Syscall::SpawnArgs),
            80 => Some(Syscall::Seek),
            81 => Some(Syscall::Fstat),
            82 => Some(Syscall::Dup),
            83 => Some(Syscall::Pipe),
            84 => Some(Syscall::Truncate),
            86 => Some(Syscall::Fcntl),
            87 => Some(Syscall::Poll),
            88 => Some(Syscall::Ioctl),
            89 => Some(Syscall::WaitSetWait),
            90 => Some(Syscall::ReadPointerEvent),
            91 => Some(Syscall::FileCapOpen),
            92 => Some(Syscall::FileCapOp),
            93 => Some(Syscall::IpcSendHandle),
            94 => Some(Syscall::IpcReceiveHandle),
            95 => Some(Syscall::NetDeviceGrant),
            96 => Some(Syscall::NetQueueOpen),
            97 => Some(Syscall::NetServiceRegister),
            98 => Some(Syscall::NetConnectGrant),
            99 => Some(Syscall::NetSocketOpen),
            100 => Some(Syscall::NetSocketOp),
            101 => Some(Syscall::GetRandom),
            102 => Some(Syscall::SigAction),
            103 => Some(Syscall::SigProcMask),
            104 => Some(Syscall::SigReturn),
            105 => Some(Syscall::SigKill),
            106 => Some(Syscall::SigThreadKill),
            107 => Some(Syscall::SigAltStack),
            108 => Some(Syscall::SigPending),
            109 => Some(Syscall::SigSuspend),
            110 => Some(Syscall::IpcSendFd),
            111 => Some(Syscall::IpcReceiveFd),
            112 => Some(Syscall::WaitSetCreate),
            113 => Some(Syscall::WaitSetCtl),
            114 => Some(Syscall::WaitSetPoll),
            115 => Some(Syscall::DisplaySetCursor),
            116 => Some(Syscall::DisplayMoveCursor),
            117 => Some(Syscall::DisplayPresentShared),
            118 => Some(Syscall::Execve),
            _ => None,
        }
    }
}

pub const E2BIG: i64 = -7;
pub const ENOEXEC: i64 = -8;
pub const EFAULT: i64 = -14;
pub const EINVAL: i64 = -22;
pub const EBADF: i64 = -9;
pub const ESRCH: i64 = -3;
pub const ENOSYS: i64 = -38;
pub const ENOTEMPTY: i64 = -39;
pub const EFBIG: i64 = -27;
pub const ESPIPE: i64 = -29;
pub const ENAMETOOLONG: i64 = -36;
pub const ENOENT: i64 = -2;
pub const EACCES: i64 = -13;
pub const EEXIST: i64 = -17;
pub const ENOTDIR: i64 = -20;
pub const EISDIR: i64 = -21;
pub const EIO: i64 = -5;
pub const ENFILE: i64 = -23;
pub const EOPNOTSUPP: i64 = -95;
pub const ECHILD: i64 = -10;
pub const EAGAIN: i64 = -11;
pub const ENOMEM: i64 = -12;
pub const ENOSPC: i64 = -28;
pub const EINTR: i64 = -4;
pub const EMSGSIZE: i64 = -90;
pub const ENOBUFS: i64 = -105;
pub const EPERM: i64 = -1;
pub const EBUSY: i64 = -16;
pub const EPIPE: i64 = -32;


#[repr(C)]
pub struct TerminalCursorInfo {
    pub x: u32,
    pub y: u32,
    pub char_width: u32,
    pub char_height: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SystemStats {
    pub process_total: u64,
    pub process_prepared: u64,
    pub process_ready: u64,
    pub process_running: u64,
    pub process_blocked: u64,
    pub process_dead: u64,
    pub process_reaped: u64,
    pub pmm_total_bytes: u64,
    pub pmm_free_bytes: u64,
    pub pmm_used_bytes: u64,
    pub heap_total_bytes: u64,
    pub heap_free_bytes: u64,
    pub heap_used_bytes: u64,
    pub heap_free_blocks: u64,
    pub ipc_queue_count: u64,
    pub ipc_queued_messages: u64,
    pub ipc_shared_regions: u64,
    pub ipc_max_queue_messages: u64,
    pub fs_files: u64,
    pub fs_directories: u64,
    pub fs_bytes: u64,
    pub fs_open_handles: u64,
    pub uptime_ticks: u64,
    pub uptime_available: u64,
    pub net_total_nics: u64,
    pub net_supported_nics: u64,
    pub net_mmio_ready_nics: u64,
    pub net_mac_ready_nics: u64,
    /// Timer frequency in Hz (`clock::TICKS_PER_SECOND`). Exposed so userspace
    /// (e.g. `dsh uptime`) can convert `uptime_ticks` to wall time WITHOUT
    /// duplicating the kernel's tick-rate invariant — single source of truth.
    pub uptime_hz: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct UserDirEntry {
    pub name: [u8; 64],
    pub name_len: usize,
    pub file_type: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct UserFileStat {
    pub file_type: u32,
    pub size: usize,
}

/// Recovery report, передаваемый в userspace через `sys_fsck`. Поле за полем
/// зеркалит `libdunit::FsckReport` (тот же `#[repr(C)]`, порядок и типы), иначе
/// раскладка разъедется. `verdict`: 0=clean, 1=degraded, 2=unrecoverable.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct UserFsckReport {
    pub primary_ok: u32,
    pub backup_ok: u32,
    pub slot_crc_ok: u32,
    pub generation: u64,
    pub nodes_total: u32,
    pub nodes_ok: u32,
    pub nodes_corrupt: u32,
    pub duplicate_paths: u32,
    pub extent_errors: u32,
    pub bitmap_errors: u32,
    pub verdict: u32,
}

const USER_SPACE_START: u64 = 0x0000_0000_0000_0000;
// Inclusive top of the canonical lower half: highest byte a user pointer may
// occupy. Checks use `end <= USER_SPACE_END`. This is numerically equivalent to
// the exclusive bound `process::USER_ADDRESS_END` (0x0000_8000_0000_0000): a
// byte at `base` is rejected iff `base > USER_SPACE_END` iff `base >= 0x8000_...`.
pub(crate) const USER_SPACE_END: u64 = 0x0000_7FFF_FFFF_FFFF;
const MAX_FD: u32 = 1024;
const MAX_USER_COPY: usize = 64 * 1024;
const MAX_USER_PATH: usize = 256;
// Upper bound on how many directory entries one readdir() call may request. The
// kernel-side scratch is heap-allocated to exactly the requested capacity, so
// this only bounds that allocation; it is large enough that `dsh` (which asks
// for 256) and typical directories are served in a single call.
const MAX_USER_DIRENTS: usize = 1024;
const USER_CONTEXT_RETURN_MAGIC: i64 = 0x0051_5953_4341_4C4C;
#[cfg(feature = "boot-smoke-tests")]
const SMOKE_USER_PAGE: usize = 0x0000_0000_0040_0000;
#[cfg(feature = "boot-smoke-tests")]
const SMOKE_USER_PATH: usize = SMOKE_USER_PAGE;
#[cfg(feature = "boot-smoke-tests")]
const SMOKE_USER_WRITE: usize = SMOKE_USER_PAGE + 64;
#[cfg(feature = "boot-smoke-tests")]
const SMOKE_USER_READ: usize = SMOKE_USER_PAGE + 128;
#[cfg(feature = "boot-smoke-tests")]
const SMOKE_USER_APPEND_A: usize = SMOKE_USER_PAGE + 192;
#[cfg(feature = "boot-smoke-tests")]
const SMOKE_USER_APPEND_B: usize = SMOKE_USER_PAGE + 256;
#[cfg(feature = "boot-smoke-tests")]
const SMOKE_USER_STDOUT: usize = SMOKE_USER_PAGE + 320;
#[cfg(feature = "boot-smoke-tests")]
const SMOKE_FS_PATH: &[u8] = b"/tmp/syscall-smoke.txt";
#[cfg(feature = "boot-smoke-tests")]
const SMOKE_FS_DATA: &[u8] = b"hello";
#[cfg(feature = "boot-smoke-tests")]
const SMOKE_APPEND_A: &[u8] = b"A";
#[cfg(feature = "boot-smoke-tests")]
const SMOKE_APPEND_B: &[u8] = b"B";
#[cfg(feature = "boot-smoke-tests")]
const SMOKE_STDOUT_DATA: &[u8] = b"[STDOUT-TEST] hello from userspace\n";

#[cfg(feature = "boot-smoke-tests")]
static SYSCALL_SMOKE_OK: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "boot-smoke-tests")]
static SYSCALL_FS_SMOKE_OK: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "boot-smoke-tests")]
static SYSCALL_FS_SEMANTICS_OK: AtomicBool = AtomicBool::new(false);

#[repr(C)]
#[derive(Clone, Copy)]
pub struct WaitStatus {
    pub kind: i32,
    pub code: i32,
}

#[cfg(feature = "boot-smoke-tests")]
#[repr(align(4096))]
struct UserSmokeStack(UnsafeCell<[u8; 4096]>);
#[cfg(feature = "boot-smoke-tests")]
unsafe impl Sync for UserSmokeStack {}

#[cfg(feature = "boot-smoke-tests")]
static USER_SMOKE_STACK: UserSmokeStack = UserSmokeStack(UnsafeCell::new([0; 4096]));

fn syscall_log(args: core::fmt::Arguments) {
    crate::serial::write_record(|writer| { let _ = writer.write_fmt(args); });
}

macro_rules! syscall_log {
    ($($arg:tt)*) => {{
        syscall_log(format_args!($($arg)*));
    }};
}

fn is_valid_user_pointer(ptr: u64, size: usize) -> bool {
    if size == 0 {
        return true;
    }

    if ptr == 0 {
        return false;
    }

    let end = ptr.saturating_add(size as u64);

    if end < ptr {
        return false;
    }

    ptr >= USER_SPACE_START && end <= USER_SPACE_END
}

fn validate_user_range(ptr: u64, size: usize) -> Result<(), i64> {
    if size > MAX_USER_COPY {
        syscall_log!("[SYSCALL] user copy too large: len={}\r\n", size);
        return Err(EINVAL);
    }

    if !is_valid_user_pointer(ptr, size) {
        syscall_log!(
            "[SYSCALL] invalid user pointer: ptr={:#x}, len={}\r\n",
            ptr,
            size
        );
        return Err(EFAULT);
    }

    Ok(())
}

fn validate_user_mapping(ptr: u64, size: usize, writable: bool) -> Result<(), i64> {
    validate_user_range(ptr, size)?;
    validate_user_pages(ptr, size, writable)
}

fn is_valid_fd_number(fd: u32) -> bool {
    fd < MAX_FD
}

mod user_memory;
mod execve;
mod execve_args;
pub use user_memory::user_copy_is_range_checked_only;
pub(crate) use user_memory::{copy_string_from_user_len,copy_buffer_from_user,copy_buffer_to_user};
use user_memory::validate_user_pages;

fn installed_seat_allows(syscall: Syscall) -> bool {
    use crate::storage::installed_session::{self, SeatUse};
    if crate::hal::installed_root_mode() != crate::hal::InstalledRootMode::DwmV1 {
        return false;
    }
    let pid = crate::process::with_current_process(|process| process.pid.0);
    if !installed_session::seat_allows(pid, SeatUse::Acquire) {
        return false;
    }
    match syscall {
        Syscall::HandleDisplayAcquire | Syscall::HandleInputAcquire => true,
        Syscall::GetFramebuffer | Syscall::FbPresent =>
            installed_session::seat_allows(pid, SeatUse::OwnedBy(crate::handle::display_owner())),
        // Pointer dispatch additionally checks the actual input master handle
        // and generation before touching user memory or the queue.
        Syscall::GetKeyEvent | Syscall::ReadPointerEvent =>
            pid.and_then(crate::input::read_token).is_some(),
        _ => false,
    }
}

#[no_mangle]
pub extern "C" fn syscall_handler(
    syscall_num: u64,
    arg0: u64,
    arg1: u64,
    arg2: u64,
    arg3: u64,
    arg4: u64,
    arg5: u64,
) -> i64 {
    #[cfg(feature = "boot-smoke-tests")]
    {
        crate::hal::assert_kernel_direction_flag();
        irq_probe::report_completed();
    }
    let wait_resume = crate::process::take_armed_wait();
    if syscall_num != Syscall::WaitSetWait as u64 {
        // A different entry cannot claim an old wait, even if it later
        // reaches the same user instruction. Only retire this dispatch's ID.
        if let Some(id) = wait_resume {
            crate::process::abandon_current_wait(id);
        }
    }
    let syscall = match Syscall::from_u64(syscall_num) {
        Some(s) => s,
        None => {
            syscall_log!("[SYSCALL] invalid syscall number: {}\r\n", syscall_num);
            return ENOSYS;
        }
    };
    // Non-Live modes deny the legacy physical seat by default. Only the
    // prepared compact DWM process can take the narrowly selected paths.
    if matches!(syscall,
        Syscall::HandleDisplayAcquire | Syscall::GetFramebuffer | Syscall::DrawPixel
        | Syscall::DrawRect | Syscall::FbPresent | Syscall::SetVideoMode
        | Syscall::DisplaySetCursor | Syscall::DisplayMoveCursor | Syscall::DisplayPresentShared
        | Syscall::HandleInputAcquire | Syscall::GetKey | Syscall::GetChar | Syscall::GetKeyEvent
        | Syscall::GetMousePos | Syscall::GetMouseState | Syscall::ReadPointerEvent)
        && crate::hal::installed_root_mode() != crate::hal::InstalledRootMode::Default
        && !installed_seat_allows(syscall)
    {
        return EPERM;
    }
    #[cfg(all(feature = "boot-smoke-tests", target_os = "none"))]
    let _io_sample = crate::ipc::profile::Call::begin(&syscall, arg2);

    match syscall {
        Syscall::Exit => sys_exit(arg0 as i32),
        Syscall::Fork => sys_fork(),
        Syscall::Exec => sys_exec(arg0 as *const u8, arg1 as usize),
        Syscall::Read => sys_read(arg0 as u32, arg1 as *mut u8, arg2 as usize),
        Syscall::Write => sys_write(arg0 as u32, arg1 as *const u8, arg2 as usize),
        Syscall::Open => sys_open(arg0 as *const u8, arg1 as usize, arg2 as u32),
        Syscall::Close => sys_close(arg0 as u32),
        Syscall::Mmap => sys_mmap(arg0 as usize, arg1 as usize, arg2 as u32, arg3 as u32, arg4 as i64, arg5),
        Syscall::SendMessage => sys_send_message(arg0 as u32, arg1 as *const u8, arg2 as usize),
        Syscall::ReceiveMessage => sys_receive_message(arg0 as *mut u8, arg1 as usize),
        Syscall::GetFramebuffer => sys_get_framebuffer(arg0 as *mut FbInfo),
        Syscall::DrawPixel => sys_draw_pixel(arg0 as u32, arg1 as u32, arg2 as u32),
        Syscall::DrawRect => sys_draw_rect(
            arg0 as u32,
            arg1 as u32,
            arg2 as u32,
            arg3 as u32,
            arg4 as u32,
        ),
        Syscall::GetKey => sys_get_key(),
        Syscall::GetMousePos => sys_get_mouse_pos(arg0 as *mut u32, arg1 as *mut u32),
        Syscall::SpawnProcess => sys_spawn_process(arg0 as *const u8, arg1 as usize),
        Syscall::WaitProcess => sys_wait_process(arg0 as u32, arg1 as *mut WaitStatus),
        Syscall::GetPid => sys_get_pid(),
        Syscall::KillProcess => sys_kill_process(arg0 as u32),
        Syscall::Sleep => sys_sleep(arg0),
        Syscall::DebugLog => sys_debug_log(arg0, arg1),
        #[cfg(feature = "boot-smoke-tests")]
        Syscall::SmokeDone => sys_smoke_done(arg0 as i32),
        Syscall::GetCwd => sys_getcwd(arg0 as *mut u8, arg1 as usize),
        Syscall::Chdir => sys_chdir(arg0 as *const u8, arg1 as usize),
        Syscall::Yield => sys_yield(),
        Syscall::GetTerminalCursor => sys_get_terminal_cursor(arg0 as *mut TerminalCursorInfo),
        Syscall::GetSystemStats => sys_get_system_stats(arg0 as *mut SystemStats),
        Syscall::Readdir => sys_readdir(
            arg0 as *const u8,
            arg1 as usize,
            arg2 as *mut UserDirEntry,
            arg3 as usize,
        ),
        Syscall::Stat => sys_stat(arg0 as *const u8, arg1 as usize, arg2 as *mut UserFileStat),
        Syscall::ThreadCreate => sys_thread_create(arg0, arg1, arg2),
        Syscall::ThreadJoin => sys_thread_join(arg0, arg1 as *mut WaitStatus),
        Syscall::ThreadExit => {
            if arg0 >> 32 == 1 && crate::process::request_thread_auto_reap().is_err() {
                EINVAL
            } else {
                sys_exit(arg0 as i32)
            }
        },
        Syscall::GetTid => crate::process::current_tid().map(|tid| tid.0 as i64).unwrap_or(0),
        Syscall::WaitEvent => sys_wait_event(arg0),
        Syscall::Munmap => sys_munmap(arg0 as usize, arg1 as usize),
        Syscall::Mprotect => sys_mprotect(arg0 as usize, arg1 as usize, arg2 as u32),
        Syscall::SharedVmCreate => sys_shared_vm_create(arg0 as usize),
        Syscall::SharedVmMap => sys_shared_vm_map(arg0, arg1 as usize, arg2 as u32),
        Syscall::SharedVmClose => sys_shared_vm_close(arg0),
        Syscall::SetThreadPointer => sys_set_thread_pointer(arg0),
        Syscall::GetThreadPointer => crate::process::current_thread_pointer()
            .map(|_| unsafe { crate::hal::get_fs_base() as i64 })
            .unwrap_or(EINVAL),
        Syscall::FutexWait => sys_futex_wait(arg0, arg1, arg2),
        Syscall::FutexWake => sys_futex_wake(arg0, arg1),
        Syscall::HandleCreateMemory => sys_handle_create_memory(arg0 as usize),
        Syscall::HandleCreateEndpoint => sys_handle_create_endpoint(arg0),
        Syscall::NetDeviceGrant => packet::grant(arg0, arg1, arg2, arg3),
        Syscall::NetServiceRegister => net_socket::register(arg0, arg1 as *const u8, arg2 as usize),
        Syscall::NetConnectGrant => net_socket::grant(arg0, arg1, arg2),
        Syscall::NetSocketOpen => net_socket::open(arg0, arg1, arg2 as *const u8, arg3 as usize),
        Syscall::NetSocketOp => net_socket::operation(
            arg0, arg1, arg2 as *const u8, arg3 as usize, arg4 as *mut u8, arg5 as usize,
        ),
        Syscall::GetRandom => sys_get_random(arg0 as *mut u8, arg1 as usize, arg2 as u64),
        Syscall::SigAction => {
            signal::sys_sig_action(arg0 as i32, arg1 as *const u8, arg2 as *mut u8, arg3 as usize)
        }
        Syscall::SigProcMask => {
            signal::sys_sig_procmask(arg0 as i32, arg1 as *const u8, arg2 as *mut u8, arg3 as usize)
        }
        Syscall::SigReturn => signal::sys_sig_return(),
        Syscall::SigKill => signal::sys_sig_kill(arg0 as i64, arg1 as i32),
        Syscall::SigThreadKill => signal::sys_sig_thread_kill(arg0, arg1 as i32),
        Syscall::SigAltStack => signal::sys_sig_altstack(arg0 as *const u8, arg1 as *mut u8),
        Syscall::SigPending => signal::sys_sig_pending(arg0 as *mut u8, arg1 as usize),
        Syscall::SigSuspend => signal::sys_sig_suspend(arg0 as *const u8, arg1 as usize),
        Syscall::IpcSendFd => attached_ipc::send_fds(arg0, arg1, arg2, arg3, arg4, arg5),
        Syscall::IpcReceiveFd => attached_ipc::receive_fds(arg0, arg1, arg2, arg3, arg4, arg5),
        Syscall::WaitSetCreate => wait_set::create_persistent(arg0 as u32),
        Syscall::WaitSetCtl => {
            wait_set::ctl_persistent(arg0 as u32, arg1 as u32, arg2 as u32, arg3, arg4 as u32, arg5)
        }
        Syscall::WaitSetPoll => {
            wait_set::poll_persistent(arg0 as u32, arg1, arg2 as usize, arg3, arg4, arg5 as usize)
        }
        Syscall::DisplaySetCursor => sys_display_set_cursor(
            arg0 as *const u32,
            arg1 as u32,
            arg2 as u32,
            arg3 as i32,
            arg4 as i32,
        ),
        Syscall::DisplayMoveCursor => sys_display_move_cursor(arg0 as i32, arg1 as i32, arg2 as u32),
        Syscall::DisplayPresentShared => sys_display_present_shared(
            arg0 as u32,
            arg1 as u32,
            arg2 as u32,
            arg3 as *const u32,
            arg4 as u32,
            arg5 as *mut u32,
        ),
        Syscall::NetQueueOpen => packet::open(arg0, arg1 as *const u8, arg2 as usize),
        Syscall::HandleRead => sys_handle_read(arg0 as u32, arg1 as *mut u8, arg2 as usize),
        Syscall::HandleWrite => sys_handle_write(arg0 as u32, arg1 as *const u8, arg2 as usize),
        Syscall::HandleMap => sys_handle_map(arg0 as u32, arg1 as usize, arg2 as usize),
        Syscall::HandleDup => sys_handle_dup(arg0 as u32, arg1 as u32),
        Syscall::HandleRights => sys_handle_rights(arg0 as u32),
        Syscall::HandleClose => sys_handle_close(arg0 as u32),
        Syscall::HandleSignal => sys_handle_signal(arg0 as u32, arg1),
        Syscall::HandleTakeSignals => sys_handle_take_signals(),
        Syscall::HandleDisplayAcquire => display::sys_handle_display_acquire(),
        Syscall::HandleTransfer => sys_handle_transfer(arg0 as u32, arg1),
        Syscall::HandleInputAcquire => sys_handle_input_acquire(),
        Syscall::HandleCreateShared => sys_handle_create_shared(arg0 as usize),
        Syscall::FbPresent => sys_fb_present(
            arg0 as *const u8,
            arg1 as u32,
            arg2 as u32,
            arg3 as u32,
            arg4 as u32,
        ),
        Syscall::HandleSharedLen => sys_handle_shared_len(arg0 as u32),
        Syscall::ReceiveMessageFrom => {
            sys_receive_message_from(arg0 as *mut u8, arg1 as usize, arg2 as *mut u32)
        }
        Syscall::GetMouseState => pointer_input::snapshot(arg0),
        Syscall::PtyCreate => sys_pty_create(),
        Syscall::PtySpawn => sys_pty_spawn(
            arg0 as *const u8,
            arg1 as usize,
            arg2 as u32,
            arg3 as *const u8,
            arg4 as usize,
            arg5 as usize,
        ),
        Syscall::PtyRead => sys_pty_read(arg0 as u32, arg1 as *mut u8, arg2 as usize),
        Syscall::PtyWrite => sys_pty_write(arg0 as u32, arg1 as *const u8, arg2 as usize),
        Syscall::PtyClose => sys_pty_close(arg0 as u32),
        Syscall::GetChar => sys_get_char(),
        Syscall::GetKeyEvent => sys_get_key_event(),
        Syscall::Unlink => sys_unlink(arg0 as *const u8, arg1 as usize),
        Syscall::Rename => sys_rename(
            arg0 as *const u8,
            arg1 as usize,
            arg2 as *const u8,
            arg3 as usize,
        ),
        Syscall::Mkdir => sys_mkdir(arg0 as *const u8, arg1 as usize),
        Syscall::SetVideoMode => sys_set_video_mode(arg0 as u32, arg1 as u32),
        Syscall::Fsync => sys_fsync(arg0 as u32),
        Syscall::Fsck => sys_fsck(arg0 as *mut UserFsckReport),
        Syscall::AbiQuery => sys_abi_query(arg0 as usize, arg1 as usize),
        Syscall::SetTidAddress => sys_set_tid_address(arg0),
        Syscall::ClockGetTime => sys_clock_gettime(arg0, arg1 as *mut u64),
        Syscall::Rmdir => sys_rmdir(arg0 as *const u8, arg1 as usize),
        Syscall::Execve => execve::run(
            arg0 as *const u8, arg1 as usize, arg2 as *const u8,
            arg3 as usize, arg4 as usize, arg5 as usize,
        ),
        Syscall::SpawnArgs => spawn_actions::spawn(
            arg0 as *const u8, arg1 as usize, arg2 as *const u8,
            arg3 as usize, arg4 as usize, arg5 as usize,
        ),
        Syscall::Fcntl => native_fd::fcntl(arg0 as u32, arg1 as u32, arg2),
        Syscall::ReadPointerEvent => pointer_input::read(arg0,arg1,arg2),
        Syscall::FileCapOpen => file_cap::open(arg0,arg1,arg2),
        Syscall::FileCapOp => file_cap::operation(arg0,arg1,arg2,arg3,arg4,arg5),
        Syscall::IpcSendHandle => attached_ipc::send(arg0,arg1,arg2,arg3,arg4,arg5),
        Syscall::IpcReceiveHandle => attached_ipc::receive(arg0,arg1,arg2,arg3),
        Syscall::WaitSetWait => wait_set::wait(arg0, arg1 as usize, arg2, arg3 as usize, arg4, arg5, wait_resume),
        Syscall::Poll => native_fd::poll(arg0 as *mut u8, arg1 as usize, arg2),
        Syscall::Ioctl => terminal_ioctl::ioctl(arg0 as u32, arg1 as u32, arg2 as *mut u8, arg3 as usize),
        Syscall::TerminalDiag => sys_terminal_diag(
            arg0 as *const u8,
            arg1 as usize,
            arg2 as *mut u8,
            arg3 as usize,
        ),
        Syscall::Seek => sys_seek(arg0 as u32, arg1 as i64, arg2 as u32),
        Syscall::Fstat => sys_fstat(arg0 as u32, arg1 as *mut UserFileStat),
        Syscall::Dup => sys_dup(arg0 as u32, arg1 as i64),
        Syscall::Pipe => sys_pipe(arg0 as *mut u32, 0),
        Syscall::Truncate => sys_truncate(arg0 as u32, arg1 as i64),
    }
}

fn handle_error_to_errno(error: crate::handle::HandleError) -> i64 {
    use crate::handle::HandleError;
    match error {
        HandleError::BadHandle => EBADF,
        HandleError::AccessDenied => EPERM,
        HandleError::WrongType => EINVAL,
        HandleError::DisplayBusy => EBUSY,
        HandleError::TooLarge => EINVAL,
        HandleError::MapFailed => ENOMEM,
        HandleError::NoSuchTarget => ENOENT,
    }
}

fn sys_handle_create_memory(len: usize) -> i64 {
    crate::process::with_current_process_mut(|process| process
            .handle_create_memory(len)
            .map(|h| h as i64)
            .unwrap_or_else(handle_error_to_errno)).unwrap_or(EINVAL)
}

fn sys_handle_create_endpoint(target_pid: u64) -> i64 {
    crate::process::with_current_process_mut(|process| {
            process.handle_create_endpoint(crate::process::ProcessId(target_pid)) as i64
        }).unwrap_or(EINVAL)
}

fn sys_handle_read(handle: u32, user_buf: *mut u8, len: usize) -> i64 {
    if len == 0 || !is_valid_user_pointer(user_buf as u64, len) {
        return EINVAL;
    }
    if let Some(Ok(Some((device, rights)))) =
        crate::process::with_current_process(|process| process.net_device(handle))
    {
        return packet::read_info(&device, rights, user_buf, len);
    }
    // Объект памяти хэндла не превышает MAX_MEMORY_OBJECT (handle.rs), поэтому
    // читать — и выделять под это ядерный буфер — больше смысла нет. Ограничение
    // ОБЯЗАТЕЛЬНО: без него процесс передаёт произвольно большой userspace-len и
    // заставляет ядро сделать `vec![0; len]` на весь свой heap → OOM-abort всего
    // ядра (DoS из любого процесса). Клампим (а не отвергаем): handle_memory_read
    // всё равно копирует min(cap, размер_объекта), так что легальное чтение не
    // усекается — объект физически не бывает больше cap.
    let cap = len.min(crate::handle::MAX_MEMORY_OBJECT).min(MAX_USER_COPY);
    if let Err(error) = validate_user_range(user_buf as u64, cap) {
        return error;
    }
    let mut scratch = alloc::vec![0u8; cap];
    let copied = match crate::process::with_current_process_mut(|process| process.handle_memory_read(handle, &mut scratch)) {
        Some(Ok(n)) => n,
        Some(Err(error)) => return handle_error_to_errno(error),
        None => return EINVAL,
    };
    if let Err(error) = copy_buffer_to_user(user_buf, &scratch[..copied]) {
        return error;
    }
    copied as i64
}

fn sys_handle_write(handle: u32, user_buf: *const u8, len: usize) -> i64 {
    if len == 0 || !is_valid_user_pointer(user_buf as u64, len) {
        return EINVAL;
    }
    if let Some(Ok(Some((device, rights)))) =
        crate::process::with_current_process(|process| process.net_device(handle))
    {
        return packet::control(&device, rights, user_buf, len);
    }
    let data = match copy_buffer_from_user(user_buf, len) {
        Ok(data) => data,
        Err(error) => return error,
    };
    crate::process::with_current_process_mut(|process| process
            .handle_memory_write(handle, &data)
            .map(|n| n as i64)
            .unwrap_or_else(handle_error_to_errno)).unwrap_or(EINVAL)
}

fn sys_handle_map(handle: u32, addr: usize, len: usize) -> i64 {
    crate::process::with_current_process_mut(|process| process
            .handle_map(handle, addr, len)
            .map(|mapped| mapped as i64)
            .unwrap_or_else(handle_error_to_errno)).unwrap_or(EINVAL)
}

fn sys_handle_shared_len(handle: u32) -> i64 {
    crate::process::with_current_process(|process| process.handle_shared_len(handle)
        .map(|len| len as i64).unwrap_or_else(handle_error_to_errno)).unwrap_or(EINVAL)
}

fn sys_handle_dup(handle: u32, new_rights: u32) -> i64 {
    crate::process::with_current_process_mut(|process| process
            .handle_dup(handle, new_rights)
            .map(|h| h as i64)
            .unwrap_or_else(handle_error_to_errno)).unwrap_or(EINVAL)
}

fn sys_handle_rights(handle: u32) -> i64 {
    crate::process::with_current_process_mut(|process| process
            .handle_rights(handle)
            .map(|r| r as i64)
            .unwrap_or_else(handle_error_to_errno)).unwrap_or(EINVAL)
}

fn sys_handle_close(handle: u32) -> i64 {
    if let Some(Some(device)) = crate::process::with_current_process_mut(|process| {
        process.take_net_device(handle)
    }) {
        drop(device);
        return 0;
    }
    match crate::process::with_current_process_mut(|process| process.handle_close(handle)) {
        Some(Ok(display_owner)) => {
            if let Some(pid) = display_owner {
                crate::handle::release_display(pid);
            }
            0
        }
        Some(Err(error)) => handle_error_to_errno(error),
        None => EINVAL,
    }
}

fn sys_handle_signal(handle: u32, value: u64) -> i64 {
    crate::process::signal_current_handle(handle, value)
        .map(|result| result.map(|_| 0).unwrap_or_else(handle_error_to_errno))
        .unwrap_or(EINVAL)
}

fn sys_handle_take_signals() -> i64 {
    crate::process::with_current_process_mut(|process| process.handle_take_signals() as i64).unwrap_or(EINVAL)
}

fn sys_handle_input_acquire() -> i64 {
    crate::process::with_current_process_mut(|process| process
            .handle_input_acquire()
            .map(|h| h as i64)
            .unwrap_or_else(handle_error_to_errno)).unwrap_or(EINVAL)
}

fn sys_handle_create_shared(len: usize) -> i64 {
    crate::process::create_current_shared(len, crate::process::SharedDestination::Handle)
        .map(|handle| handle as i64)
        .unwrap_or_else(process_error_to_errno)
}

fn sys_handle_transfer(handle: u32, target_pid: u64) -> i64 {
    let target = crate::process::ProcessId(target_pid);
    // Проверяем существование цели ДО изъятия объекта из таблицы-источника,
    // чтобы неудачная передача не «съела» capability.
    let self_pid = match crate::process::with_current_process(|process| process.pid) {
        Some(pid) => pid, None => return EINVAL,
    };
    if target != self_pid && !crate::process::process_exists(target) { return ENOENT; }
    let mut transfer = match crate::process::with_current_process_mut(|process| process.handle_reserve_for_transfer(handle)) {
        Some(Ok(transfer)) => transfer,
        Some(Err(error)) => return handle_error_to_errno(error),
        None => return EINVAL,
    };
    let result = crate::process::with_process_mut(target, |process| {
        if matches!(process.state, crate::process::ProcessState::Dead | crate::process::ProcessState::Reaped) {
            return Err(crate::process::ProcessError::NoSuchProcess);
        }
        Ok(transfer.install(process, u32::MAX))
    });
    crate::process::with_current_process_mut(|process| transfer.finish_source(process, handle));
    match result {
        Ok(new_handle) => new_handle as i64,
        Err(_) => ENOENT,
    }
}

fn sys_exit(code: i32) -> i64 {
    if let Some(pid) = crate::process::request_current_user_exit(code) {
        let tid = crate::process::current_tid().map(|id| id.0).unwrap_or(pid.0);
        if tid == pid.0 {
            crate::process::run_clear_child_tid_on_exit();
            syscall_log!("[PROCESS-RUN] exited pid={} code={}\r\n", pid.0, code);
        } else {
            syscall_log!("[THREAD] exited tid={} pid={} code={}\r\n", tid, pid.0, code);
        }
        return USER_CONTEXT_RETURN_MAGIC;
    }

    0
}

fn sys_fork() -> i64 {
    ENOSYS
}

fn sys_exec(path: *const u8, path_len: usize) -> i64 {
    if let Err(error) = copy_string_from_user_len(path, path_len, MAX_USER_PATH) {
        return error;
    }
    ENOSYS
}

fn sys_read(fd: u32, buf: *mut u8, count: usize) -> i64 {
    if !is_valid_fd_number(fd) {
        return EBADF;
    }

    if count == 0 {
        return 0;
    }

    if let Err(error) = validate_user_range(buf as u64, count) {
        return error;
    }

    let entry = match crate::process::get_fd(fd) {
        Some(entry) => entry,
        None => return EBADF,
    };
    let vfs_fd = match entry.target {
        crate::process::FdTarget::Stdin => {
            // PTY slave? Drain the master→slave ring before the legacy path.
            if let Some(endpoint) = entry.terminal.as_ref() {
                let mut pty_buf = alloc::vec![0; count.min(crate::pty::PTY_RING_CAP)];
                match crate::pty::slave_read_stdin(endpoint, &mut pty_buf) {
                    Some(crate::pty::SlaveRead::Data(read)) => {
                        if let Err(error) = copy_buffer_to_user(buf, &pty_buf[..read]) {
                            return error;
                        }
                        return read as i64;
                    }
                    Some(crate::pty::SlaveRead::WouldBlock) => return EAGAIN,
                    Some(crate::pty::SlaveRead::Eof) => return 0,
                    None => {}
                }
            }
            let mut input = Vec::new();
            input.resize(count, 0);
            match crate::process::take_terminal_stdin_for_current(&mut input) {
                Ok(Some(read)) => {
                    if let Err(error) = copy_buffer_to_user(buf, &input[..read]) {
                        return error;
                    }
                    return read as i64;
                }
                Ok(None) => {
                    if crate::process::request_terminal_stdin_for_current().is_ok() {
                        return EAGAIN;
                    }
                    return 0;
                }
                Err(error) => return process_error_to_errno(error),
            }
        }
        crate::process::FdTarget::Stdout | crate::process::FdTarget::Stderr => return EBADF,
        crate::process::FdTarget::Pipe { id, write: false } => {
            return sys_pipe_read(id, buf, count, entry.status() & 64 != 0);
        }
        crate::process::FdTarget::Pipe { .. } => return EBADF, // read on write end
        crate::process::FdTarget::Packet { generation, access } => {
            return packet::read(generation, access, buf, count);
        }
        target @ (crate::process::FdTarget::NetSocket { .. } | crate::process::FdTarget::NetService { .. }) => {
            return net_socket::read(target, buf, count);
        }
        crate::process::FdTarget::WaitSet { .. } | crate::process::FdTarget::DisplayFence { .. } => {
            return EBADF
        }
        crate::process::FdTarget::Vfs(vfs_fd) => vfs_fd,
    };

    let mut kernel_buf = Vec::new();
    kernel_buf.resize(count, 0);

    let bytes_read = match crate::fs::vfs::pin_file(vfs_fd)
        .and_then(|file| file.read(&mut kernel_buf)).map_err(vfs_error_to_errno)
    {
        Ok(bytes_read) => bytes_read,
        Err(error) => return error,
    };

    if let Err(error) = copy_buffer_to_user(buf, &kernel_buf[..bytes_read]) {
        return error;
    }

    bytes_read as i64
}

fn sys_pipe(fds: *mut u32, flags: u32) -> i64 {
    if flags & !(64 | 128) != 0 { return EINVAL; }
    if let Err(error) = validate_user_range(fds as u64, 2 * core::mem::size_of::<u32>()) {
        return error;
    }
    // create() sets both end refcounts to 1 for the two fds we are about to
    // install, so the fds are added without an extra retain.
    let id = crate::pipe::create();
    let read_fd = match crate::process::allocate_fd(crate::process::FdEntry::pipe(id, false)) {
        Ok(fd) => fd,
        Err(error) => {
            let _ = crate::pipe::release(id, false);
            let _ = crate::pipe::release(id, true);
            return process_error_to_errno(error);
        }
    };
    let write_fd = match crate::process::allocate_fd(crate::process::FdEntry::pipe(id, true)) {
        Ok(fd) => fd,
        Err(error) => {
            let _ = crate::process::drop_fd(read_fd); // releases the read end
            let _ = crate::pipe::release(id, true); // write end never installed
            return process_error_to_errno(error);
        }
    };
    for fd in [read_fd, write_fd] {
        if let Some(entry) = crate::process::get_fd(fd) { entry.set_status(entry.status() | (flags & 64)); }
        if flags & 128 != 0 { let _ = crate::process::with_current_process_mut(|process| process.set_cloexec(fd, true)); }
    }
    let out = [read_fd, write_fd];
    let bytes = unsafe {
        core::slice::from_raw_parts(out.as_ptr() as *const u8, core::mem::size_of::<[u32; 2]>())
    };
    if let Err(error) = copy_buffer_to_user(fds as *mut u8, bytes) {
        let _ = crate::process::drop_fd(read_fd);
        let _ = crate::process::drop_fd(write_fd);
        return error;
    }
    0
}

fn sys_pipe_read(id: u64, buf: *mut u8, count: usize, nonblocking: bool) -> i64 {
    let mut kbuf = Vec::new();
    kbuf.resize(count, 0);
    let checkpoint = crate::process::wait_checkpoint();
    match crate::pipe::read(id, &mut kbuf) {
        crate::pipe::PipeRead::Data(n) => {
            let copied = copy_buffer_to_user(buf, &kbuf[..n]);
            // Data was already drained, including when copyout fails.
            crate::process::wake_pipe_write_waiters(id);
            copied.map_or_else(|error| error, |()| n as i64)
        }
        crate::pipe::PipeRead::Eof => 0,
        crate::pipe::PipeRead::WouldBlock if nonblocking => EAGAIN,
        crate::pipe::PipeRead::WouldBlock => match crate::process::pipe_block_current(id, checkpoint) {
            Ok(()) => USER_CONTEXT_RETURN_MAGIC,
            Err(error) => process_error_to_errno(error),
        },
    }
}

fn sys_pipe_write(id: u64, data: &[u8], nonblocking: bool) -> i64 {
    let checkpoint = crate::process::wait_checkpoint();
    match crate::pipe::write(id, data) {
        crate::pipe::PipeWrite::Wrote(n) => {
            // New data — wake any reader blocked on an empty pipe.
            crate::process::wake_pipe_read_waiters(id);
            n as i64
        }
        crate::pipe::PipeWrite::Broken => EPIPE,
        crate::pipe::PipeWrite::WouldBlock if nonblocking => EAGAIN,
        crate::pipe::PipeWrite::WouldBlock => match crate::process::pipe_block_current(id, checkpoint) {
            Ok(()) => USER_CONTEXT_RETURN_MAGIC,
            Err(error) => process_error_to_errno(error),
        },
    }
}

fn sys_dup(oldfd: u32, newfd: i64) -> i64 {
    if !is_valid_fd_number(oldfd) {
        return EBADF;
    }
    // newfd < 0 => dup (lowest free fd); newfd >= 0 => dup2 to exactly that fd.
    let target = if newfd < 0 {
        None
    } else {
        if newfd as u64 >= MAX_FD as u64 {
            return EBADF;
        }
        Some(newfd as u32)
    };
    let (new_fd, cleanup) = match crate::process::dup_fd(oldfd, target) {
        Ok(result) => result,
        Err(error) => return process_error_to_errno(error),
    };
    // dup2 may have displaced an open fd whose last reference is now gone.
    apply_fd_cleanup(cleanup);
    new_fd as i64
}

fn sys_fstat(fd: u32, stat: *mut UserFileStat) -> i64 {
    if !is_valid_fd_number(fd) {
        return EBADF;
    }
    if let Err(error) = validate_user_range(stat as u64, core::mem::size_of::<UserFileStat>()) {
        return error;
    }
    // stat-by-fd only applies to real VFS files (not stdio streams).
    let vfs_fd = match crate::process::get_fd(fd).map(|entry| entry.target) {
        Some(crate::process::FdTarget::Vfs(vfs_fd)) => vfs_fd,
        Some(_) => return EINVAL,
        None => return EBADF,
    };
    let file_stat = match crate::fs::vfs::pin_file(vfs_fd)
        .and_then(|file| file.stat()).map_err(vfs_error_to_errno)
    {
        Ok(stat) => stat,
        Err(error) => return error,
    };
    let user_stat = UserFileStat {
        file_type: user_file_type(file_stat.file_type),
        size: file_stat.size,
    };
    let bytes = unsafe {
        core::slice::from_raw_parts(
            &user_stat as *const UserFileStat as *const u8,
            core::mem::size_of::<UserFileStat>(),
        )
    };
    match copy_buffer_to_user(stat as *mut u8, bytes) {
        Ok(()) => 0,
        Err(error) => error,
    }
}

fn sys_seek(fd: u32, offset: i64, whence: u32) -> i64 {
    if !is_valid_fd_number(fd) {
        return EBADF;
    }
    // Only real VFS files are seekable; stdio streams return ESPIPE like a pipe.
    let vfs_fd = match crate::process::get_fd(fd).map(|entry| entry.target) {
        Some(crate::process::FdTarget::Vfs(vfs_fd)) => vfs_fd,
        Some(_) => return ESPIPE,
        None => return EBADF,
    };
    match crate::fs::vfs::pin_file(vfs_fd)
        .and_then(|file| file.seek(offset, whence)).map_err(vfs_error_to_errno)
    {
        Ok(pos) => pos as i64,
        Err(error) => error,
    }
}

fn sys_truncate(fd: u32, length: i64) -> i64 {
    if !is_valid_fd_number(fd) {
        return EBADF;
    }
    if length < 0 {
        return EINVAL;
    }
    // Only real VFS files can be truncated; pipes/stdio streams -> EINVAL.
    let vfs_fd = match crate::process::get_fd(fd).map(|entry| entry.target) {
        Some(crate::process::FdTarget::Vfs(vfs_fd)) => vfs_fd,
        Some(_) => return EINVAL,
        None => return EBADF,
    };
    match crate::fs::vfs::pin_file(vfs_fd)
        .and_then(|file| file.ftruncate(length as u64)).map_err(vfs_error_to_errno)
    {
        Ok(()) => 0,
        Err(error) => error,
    }
}

fn sys_write(fd: u32, buf: *const u8, count: usize) -> i64 {
    if !is_valid_fd_number(fd) {
        return EBADF;
    }

    if count == 0 {
        return 0;
    }

    let entry = crate::process::get_fd(fd);
    use crate::process::FdTarget;
    match entry.as_ref().map(|entry| entry.target) {
        Some(FdTarget::Packet { generation, access }) => return packet::write(generation, access, buf, count),
        Some(target @ (FdTarget::NetSocket { .. } | FdTarget::NetService { .. })) => {
            return net_socket::write(target, buf, count);
        }
        Some(FdTarget::WaitSet { .. } | FdTarget::DisplayFence { .. }) => return EBADF,
        _ => {}
    }

    let data = match copy_buffer_from_user(buf, count) {
        Ok(data) => data,
        Err(error) => return error,
    };

    let entry = match entry {
        Some(entry) => entry,
        None => return EBADF,
    };
    let vfs_fd = match entry.target {
        crate::process::FdTarget::Stdout | crate::process::FdTarget::Stderr => {
            let tag = if matches!(entry.target, crate::process::FdTarget::Stderr) { "STDERR" } else { "STDOUT" };
            let routed = entry.terminal.as_ref().and_then(|endpoint| crate::pty::slave_write_stdout(endpoint, &data));
            match routed {
                Some(Ok(0)) => return EAGAIN,
                Some(Ok(count)) => { write_stdio(tag, &data[..count]); return count as i64; }
                Some(Err(())) => return EPIPE,
                None => { write_stdio(tag, &data); write_terminal_foreground(&data); return data.len() as i64; }
            }
        }
        crate::process::FdTarget::Stdin => return EBADF,
        crate::process::FdTarget::Pipe { id, write: true } => {
            return sys_pipe_write(id, &data, entry.status() & 64 != 0);
        }
        crate::process::FdTarget::Pipe { .. } => return EBADF, // write on read end
        FdTarget::Packet { .. }
        | FdTarget::NetSocket { .. }
        | FdTarget::NetService { .. }
        | FdTarget::WaitSet { .. }
        | FdTarget::DisplayFence { .. } => {
            unreachable!("owner-bound write handled before copy")
        }

        crate::process::FdTarget::Vfs(vfs_fd) => vfs_fd,
    };

    match crate::fs::vfs::pin_file(vfs_fd)
        .and_then(|file| file.write(&data)).map_err(vfs_error_to_errno)
    {
        Ok(bytes_written) => bytes_written as i64,
        Err(error) => error,
    }
}

fn sys_open(path: *const u8, path_len: usize, flags: u32) -> i64 {
    let path = match copy_string_from_user_len(path, path_len, MAX_USER_PATH) {
        Ok(path) => path,
        Err(error) => return error,
    };

    let descriptor_flags = flags & (64 | 128);
    let flags = match open_flags_from_u32(flags & !(64 | 128)) {
        Ok(flags) => flags,
        Err(error) => return error,
    };

    let cwd = match crate::process::with_current_process(|process| process.cwd.clone()) {
        Some(value) => value,
        None => return EINVAL,
    };

    let vfs_fd = match crate::fs::vfs::open_path(&cwd, &path, flags).map_err(vfs_error_to_errno) {
        Ok(fd) => fd,
        Err(error) => return error,
    };

    match crate::process::open_vfs_fd(vfs_fd) {
        Ok(fd) => {
            if let Some(entry) = crate::process::get_fd(fd) {
                entry.set_status((flags.bits() & (1 | 2 | 16)) | (descriptor_flags & 64));
            }
            if descriptor_flags & 128 != 0 {
                let _ = crate::process::with_current_process_mut(|process| process.set_cloexec(fd, true));
            }
            fd as i64
        },
        Err(error) => {
            let _ = crate::fs::vfs::close_fd(vfs_fd);
            process_error_to_errno(error)
        }
    }
}

/// System locations that structural FS mutations (unlink/rename/mkdir) must
/// never touch: the read-only asset tree, the app binaries, the OS-owned
/// virtual dirs, and the DWM system-settings tree. User-writable areas
/// (/tmp, /usr, /cfg, /persist) are intentionally excluded so the file manager
/// can operate there. Asset entries are additionally `MemData::Static` in
/// MemFS, which refuses mutation on its own (defense in depth).
const PROTECTED_ROOTS: [&str; 6] = ["/assets", "/app", "/system", "/kernel", "/proc", "/dev"];

/// True if `abs` (an already-normalized absolute path) is one of the protected
/// roots or lives underneath one.
fn path_is_protected(abs: &str) -> bool {
    PROTECTED_ROOTS.iter().any(|root| {
        abs == *root
            || (abs.len() > root.len()
                && abs.as_bytes()[root.len()] == b'/'
                && &abs[..root.len()] == *root)
    })
}

fn normalize_current_path<'a>(path: &str, buffer: &'a mut [u8; 256]) -> Result<&'a str, i64> {
    crate::process::with_current_process(|process| {
        crate::fs::vfs::normalize_path_into(path, &process.cwd, buffer)
    }).ok_or(EINVAL)?.map_err(vfs_error_to_errno)
}

fn mutate_path(
    path: *const u8,
    path_len: usize,
    mutation: impl FnOnce(&mut dyn crate::fs::vfs::FileSystem, &str) -> crate::fs::vfs::Result<()>,
) -> i64 {
    let path = match copy_string_from_user_len(path, path_len, MAX_USER_PATH) {
        Ok(path) => path,
        Err(error) => return error,
    };
    let mut buffer = [0; 256];
    let abs = match normalize_current_path(&path, &mut buffer) {
        Ok(abs) => abs,
        Err(error) => return error,
    };
    if path_is_protected(abs) {
        return EACCES;
    }
    match crate::fs::vfs::on_path(abs, mutation) {
        Ok(()) => 0,
        Err(error) => vfs_error_to_errno(error),
    }
}

fn sys_unlink(path: *const u8, path_len: usize) -> i64 {
    mutate_path(path, path_len, |fs, path| fs.remove(path))
}

fn sys_rmdir(path: *const u8, path_len: usize) -> i64 {
    mutate_path(path, path_len, |fs, path| fs.remove_dir(path))
}

/// Run one PRIVILEGED terminal diagnostic (lspci/usb/blk/.../mkfs.dunit/...) and
/// return its rendered text to userspace. This is the bridge that lets the
/// userspace shell (`dsh`) reach parity with the kernel terminal for commands
/// that need kernel-owned hardware/block access — the shell can't touch PCI/
/// AHCI/block itself (§10). It REUSES the kernel's own formatters (one source of
/// truth, same output both terminals show) and is GATED to a whitelist in
/// `shell::run_terminal_diag`, so it can never run an arbitrary kernel-shell
/// command. SECURITY: the mutating admin verbs (blkwrite/mkfs/mount/install)
/// additionally require the privileged (system-control) capability — see
/// `shell::terminal_diag_is_mutating` and the check below; read-only
/// diagnostics stay open to any caller.
fn sys_terminal_diag(
    line_ptr: *const u8,
    line_len: usize,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i64 {
    if out_cap == 0 {
        return EINVAL;
    }
    let line = match copy_string_from_user_len(line_ptr, line_len, MAX_USER_PATH) {
        Ok(l) => l,
        Err(error) => return error,
    };
    // The mutating verbs (blkwrite / mkfs / mount / install) write disk or run
    // the installer — require the privileged capability so an ordinary process
    // cannot reformat the disk through this diagnostic syscall. Read-only
    // diagnostics stay open to any caller.
    if crate::shell::terminal_diag_is_raw_disk(&line)
        && crate::hal::installed_root_mode() != crate::hal::InstalledRootMode::Default
    {
        return EPERM;
    }
    if crate::shell::terminal_diag_is_mutating(&line) && !crate::process::current_is_privileged() {
        return EPERM;
    }
    let mut sink = crate::shell::StringSink::new();
    if !crate::shell::run_terminal_diag(&mut sink, &line) {
        // Not a whitelisted diagnostic — the gate rejects it rather than
        // falling through to the general kernel shell.
        return EINVAL;
    }
    let bytes = sink.buf.as_bytes();
    let n = core::cmp::min(bytes.len(), out_cap);
    if let Err(error) = copy_buffer_to_user(out_ptr, &bytes[..n]) {
        return error;
    }
    n as i64
}

fn sys_mkdir(path: *const u8, path_len: usize) -> i64 {
    mutate_path(path, path_len, |fs, path| fs.mkdir(path))
}

fn sys_rename(
    old_path: *const u8,
    old_len: usize,
    new_path: *const u8,
    new_len: usize,
) -> i64 {
    let old = match copy_string_from_user_len(old_path, old_len, MAX_USER_PATH) {
        Ok(old) => old,
        Err(error) => return error,
    };
    let new = match copy_string_from_user_len(new_path, new_len, MAX_USER_PATH) {
        Ok(new) => new,
        Err(error) => return error,
    };

    let cwd = match crate::process::with_current_process(|process| process.cwd.clone()) {
        Some(value) => value,
        None => return EINVAL,
    };

    let mut old_buffer = [0; 256];
    let mut new_buffer = [0; 256];
    let old_abs = match crate::fs::vfs::normalize_path_into(&old, &cwd, &mut old_buffer) {
        Ok(abs) => abs,
        Err(error) => return vfs_error_to_errno(error),
    };
    let new_abs = match crate::fs::vfs::normalize_path_into(&new, &cwd, &mut new_buffer) {
        Ok(abs) => abs,
        Err(error) => return vfs_error_to_errno(error),
    };
    if path_is_protected(old_abs) || path_is_protected(new_abs) {
        return EACCES;
    }

    match crate::fs::vfs::rename_path(old_abs, new_abs) {
        Ok(()) => 0,
        Err(error) => vfs_error_to_errno(error),
    }
}

fn sys_close(fd: u32) -> i64 {
    if !is_valid_fd_number(fd) { return EBADF; }
    match crate::process::drop_fd(fd) {
        Ok(cleanup) => { apply_fd_cleanup(cleanup); 0 }
        Err(error) => process_error_to_errno(error),
    }
}

/// Finish a close/dup2 that dropped the last reference to a shared object.
fn apply_fd_cleanup(cleanup: crate::process::FdCleanup) {
    match cleanup {
        crate::process::FdCleanup::None => {}
        crate::process::FdCleanup::CloseVfs(vfs_fd) => {
            let _ = crate::fs::vfs::close_fd(vfs_fd);
        }
        crate::process::FdCleanup::ClosePacket(generation) => {
            crate::drivers::net::packet::close(generation);
        }
        crate::process::FdCleanup::CloseSocket(target) => net_socket::close(target),
        crate::process::FdCleanup::WakePipe(id) => {
            crate::process::wake_pipe_waiters(id);
        }
        crate::process::FdCleanup::CloseWaitSet(id) => {
            crate::wait_set::destroy(id);
        }
    }
}

fn sys_fsync(fd: u32) -> i64 {
    if !is_valid_fd_number(fd) {
        return EBADF;
    }

    let entry = match crate::process::get_fd(fd) {
        Some(entry) => entry,
        None => return EBADF,
    };

    match entry.target {
        // The standard streams have no persistent backing to flush.
        crate::process::FdTarget::Stdin
        | crate::process::FdTarget::Stdout
        | crate::process::FdTarget::Stderr => 0,
        crate::process::FdTarget::Vfs(vfs_fd) => {
            match crate::fs::vfs::pin_file(vfs_fd)
                .and_then(|file| file.fsync()).map_err(vfs_error_to_errno)
            {
                Ok(()) => 0,
                Err(error) => error,
            }
        }
        crate::process::FdTarget::Pipe { .. }
        | crate::process::FdTarget::Packet { .. }
        | crate::process::FdTarget::NetSocket { .. }
        | crate::process::FdTarget::NetService { .. }
        | crate::process::FdTarget::WaitSet { .. }
        | crate::process::FdTarget::DisplayFence { .. } => EINVAL,
    }
}

/// Проверяет целостность установленной Dunit-ФС и копирует recovery report в
/// userspace. Механизм: ядро владеет блочным доступом, поэтому проверку делает
/// in-kernel `dunitfs::fsck`; `fsck_dunit` — лишь CLI поверх этого. Серийный
/// вывод оставлен за CLI (здесь не эмитим), чтобы не задваивать строки.
fn sys_fsck(out: *mut UserFsckReport) -> i64 {
    if let Err(error) = validate_user_mapping(out as u64, core::mem::size_of::<UserFsckReport>(), true) {
        return error;
    }
    let target = match crate::hal::installed_root_mode() {
        crate::hal::InstalledRootMode::Default => crate::fs::dunitfs::locate_dunit_partition(),
        crate::hal::InstalledRootMode::Installed | crate::hal::InstalledRootMode::SessionV1
        | crate::hal::InstalledRootMode::DwmV1 => {
            crate::fs::dunitfs::installed_data_partition()
        },
        crate::hal::InstalledRootMode::Recovery => None,
    };
    let Some((device, start, blocks)) = target else {
        return ENOENT;
    };
    let report = match crate::fs::dunitfs::fsck(device, start, blocks) {
        Ok(report) => report,
        Err(crate::fs::dunitfs::DunitFsError::OutOfMemory) => return ENOMEM,
        Err(_) => return EIO,
    };
    let user = UserFsckReport {
        primary_ok: report.primary_ok as u32,
        backup_ok: report.backup_ok as u32,
        slot_crc_ok: report.slot_crc_ok as u32,
        generation: report.generation,
        nodes_total: report.nodes_total,
        nodes_ok: report.nodes_ok,
        nodes_corrupt: report.nodes_corrupt,
        duplicate_paths: report.duplicate_paths,
        extent_errors: report.extent_errors,
        bitmap_errors: report.bitmap_errors,
        verdict: report.verdict.code(),
    };
    let bytes = unsafe {
        core::slice::from_raw_parts(
            &user as *const UserFsckReport as *const u8,
            core::mem::size_of::<UserFsckReport>(),
        )
    };
    if let Err(error) = copy_buffer_to_user(out as *mut u8, bytes) {
        return error;
    }
    0
}

fn user_file_type(file_type: crate::fs::vfs::FileType) -> u32 {
    match file_type {
        crate::fs::vfs::FileType::File => 1,
        crate::fs::vfs::FileType::Directory => 2,
        crate::fs::vfs::FileType::Device => 3,
    }
}

fn user_direntry_bytes(entry: &crate::fs::vfs::DirEntry) -> [u8; core::mem::size_of::<UserDirEntry>()] {
    let name = entry.name().as_bytes();
    let mut bytes = [0; core::mem::size_of::<UserDirEntry>()];
    bytes[..name.len()].copy_from_slice(name);
    bytes[64..72].copy_from_slice(&(name.len() as u64).to_le_bytes());
    bytes[72..76].copy_from_slice(&user_file_type(entry.file_type).to_le_bytes());
    bytes
}

fn validate_user_direntries(ptr: u64, capacity: usize) -> Result<(), i64> {
    if capacity > MAX_USER_DIRENTS {
        return Err(EINVAL);
    }
    let bytes = capacity.checked_mul(core::mem::size_of::<UserDirEntry>()).ok_or(EINVAL)?;
    if bytes == 0 {
        return Ok(());
    }
    // A directory snapshot may legitimately exceed MAX_USER_COPY. Its own
    // entry cap bounds the full preflight; each record is copied and its
    // writable mapping revalidated independently by copy_buffer_to_user.
    validate_user_pages(ptr, bytes, true)
}

fn copy_user_direntries(ptr: u64, entries: &[crate::fs::vfs::DirEntry], count: usize) -> Result<(), i64> {
    for (index, entry) in entries.iter().take(count).enumerate() {
        let bytes = user_direntry_bytes(entry);
        let offset = index.checked_mul(bytes.len()).ok_or(EFAULT)?;
        let address = ptr.checked_add(offset as u64).ok_or(EFAULT)?;
        copy_buffer_to_user(address as *mut u8, &bytes)?;
    }
    Ok(())
}

fn sys_readdir(
    path: *const u8,
    path_len: usize,
    entries: *mut UserDirEntry,
    capacity: usize,
) -> i64 {
    let path = match copy_string_from_user_len(path, path_len, MAX_USER_PATH) {
        Ok(path) => path,
        Err(error) => return error,
    };
    if let Err(error) = validate_user_direntries(entries as u64, capacity) {
        return error;
    }

    let mut path_buffer = [0; 256];
    let normalized = match normalize_current_path(&path, &mut path_buffer) {
        Ok(path) => path,
        Err(error) => return error,
    };
    let mut kernel_entries = Vec::new();
    if kernel_entries.try_reserve_exact(capacity).is_err() {
        return ENOMEM;
    }
    kernel_entries.resize(capacity, crate::fs::vfs::DirEntry::empty());
    let count = match crate::fs::vfs::on_path(normalized, |fs, relative| {
        fs.readdir_into(relative, &mut kernel_entries)
    }).map_err(vfs_error_to_errno) {
        Ok(count) => count,
        Err(error) => return error,
    };

    if let Err(error) = copy_user_direntries(entries as u64, &kernel_entries, count) {
        return error;
    }

    count as i64
}

fn sys_stat(path: *const u8, path_len: usize, stat: *mut UserFileStat) -> i64 {
    let path = match copy_string_from_user_len(path, path_len, MAX_USER_PATH) {
        Ok(path) => path,
        Err(error) => return error,
    };
    if let Err(error) = validate_user_range(stat as u64, core::mem::size_of::<UserFileStat>()) {
        return error;
    }

    let mut path_buffer = [0; 256];
    let normalized = match normalize_current_path(&path, &mut path_buffer) {
        Ok(path) => path,
        Err(error) => return error,
    };
    let file_stat = match crate::fs::vfs::stat_path(normalized).map_err(vfs_error_to_errno) {
        Ok(stat) => stat,
        Err(error) => return error,
    };
    let user_stat = UserFileStat {
        file_type: user_file_type(file_stat.file_type),
        size: file_stat.size,
    };
    let bytes = unsafe {
        core::slice::from_raw_parts(
            &user_stat as *const UserFileStat as *const u8,
            core::mem::size_of::<UserFileStat>(),
        )
    };
    match copy_buffer_to_user(stat as *mut u8, bytes) {
        Ok(()) => 0,
        Err(error) => error,
    }
}

fn write_stdio(label: &str, data: &[u8]) {
    crate::serial::write_record(|writer| {
        let _ = write!(writer, "[{}] ", label);
        for &byte in data {
            let _ = writer.write_char(byte as char);
        }
        if !data.ends_with(b"\n") {
            let _ = writer.write_str("\r\n");
        }
    });
}

fn write_terminal_foreground(data: &[u8]) {
    match crate::process::current_process_output_sink() {
        Some(crate::process::ProcessOutputSink::Terminal) => {
            let Some(mut console) = crate::terminal::console() else {
                return;
            };
            match core::str::from_utf8(data) {
                Ok(text) => console.write_display_str(text),
                Err(_) => {
                    for byte in data {
                        console.write_display_str(core::str::from_utf8(&[*byte]).unwrap_or("?"));
                    }
                }
            }
        }
        _ => {}
    }
}

fn sys_mmap(addr: usize, length: usize, prot: u32, flags: u32, fd: i64, offset: u64) -> i64 {
    const MAP_SHARED: u32 = 1;
    const MAP_PRIVATE: u32 = 2;
    const MAP_FIXED: u32 = 16;
    const MAP_ANONYMOUS: u32 = 32;
    const MAP_GUARD: u32 = 64;
    let share_bits = flags & (MAP_SHARED | MAP_PRIVATE);
    if length == 0 || prot & !7 != 0 || prot & 6 == 6
        || flags & !(MAP_SHARED | MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS | MAP_GUARD) != 0
        || share_bits.count_ones() != 1
        || (flags & MAP_FIXED != 0 && (addr == 0 || flags & MAP_GUARD != 0))
        || (flags & MAP_SHARED != 0 && (flags & (MAP_ANONYMOUS | MAP_GUARD)) != 0)
        || addr & 4095 != 0
    {
        return EINVAL;
    }
    if flags & MAP_ANONYMOUS == 0 {
        return native_fd::map_file(addr, length, prot, flags, fd, offset);
    }
    // Anonymous legacy callers use only four arguments; fd/offset registers
    // are deliberately ignored rather than interpreting uninitialized values.
    let (res, retired) = crate::process::with_current_process_mut(|process| {
        let res = process
            .map_anonymous_with_options(
                addr,
                length,
                prot & 2 != 0,
                prot & 4 != 0,
                flags & MAP_GUARD != 0,
                prot != 0,
                flags & MAP_FIXED != 0,
            )
            .map(|mapped| mapped as i64)
            .unwrap_or_else(process_error_to_errno);
        let retired = process.take_retired_lazy();
        (res, retired)
    })
    .unwrap_or((EINVAL, Default::default()));
    drop(retired);
    res
}

fn sys_munmap(addr: usize, length: usize) -> i64 {
    crate::process::unmap_current_range(addr, length)
        .map(|_| 0)
        .unwrap_or_else(process_error_to_errno)
}

fn sys_mprotect(addr: usize, length: usize, prot: u32) -> i64 {
    const PROT_READ: u32 = 1;
    const PROT_WRITE: u32 = 2;
    const PROT_EXEC: u32 = 4;
    if prot & !(PROT_READ | PROT_WRITE | PROT_EXEC) != 0
        || prot & (PROT_WRITE | PROT_EXEC) == (PROT_WRITE | PROT_EXEC)
    {
        return EINVAL;
    }
    crate::process::protect_current_range(
        addr,
        length,
        prot & PROT_WRITE != 0,
        prot & PROT_EXEC != 0,
        prot != 0,
    )
    .map(|_| 0)
    .unwrap_or_else(process_error_to_errno)
}

fn sys_shared_vm_create(length: usize) -> i64 {
    crate::process::create_current_shared(length, crate::process::SharedDestination::Vm)
        .map(|id| id as i64)
        .unwrap_or_else(process_error_to_errno)
}

fn sys_shared_vm_map(id: u64, addr: usize, prot: u32) -> i64 {
    if prot != 1 && prot != 3 { return EINVAL; }
    crate::process::with_current_process_mut(|process| process.map_shared_vm(id, addr, prot & 2 != 0)
            .map(|mapped| mapped as i64).unwrap_or_else(process_error_to_errno)).unwrap_or(EINVAL)
}

fn sys_shared_vm_close(id: u64) -> i64 {
    crate::process::with_current_process_mut(|process| process.close_shared_vm(id)
            .map(|_| 0).unwrap_or_else(process_error_to_errno)).unwrap_or(EINVAL)
}

fn sys_set_thread_pointer(base: u64) -> i64 {
    if base > USER_SPACE_END || (base != 0 && !is_valid_user_pointer(base, 1)) {
        return EINVAL;
    }
    match crate::process::set_current_thread_pointer(base) {
        Ok(()) => 0,
        Err(error) => process_error_to_errno(error),
    }
}

/// Register (or clear, when `addr == 0`) the calling thread's clear-child-tid
/// word and return its tid. On thread exit the kernel writes 0 to the word and
/// wakes futex waiters — the native equivalent of Linux `set_tid_address` /
/// `CLONE_CHILD_CLEARTID`, which musl uses to release `__thread_list_lock`.
fn sys_set_tid_address(addr: u64) -> i64 {
    if addr != 0 && (addr % 4 != 0 || !is_valid_user_pointer(addr, 4)) {
        return EINVAL;
    }
    crate::process::set_current_clear_child_tid(addr);
    crate::process::current_tid().map(|tid| tid.0 as i64).unwrap_or(0)
}

/// CLOCK_REALTIME uses bootloader UTC, CLOCK_MONOTONIC uses the selected monotonic source.
/// Missing wall-clock metadata returns an explicit error.
fn sys_clock_gettime(clock_id: u64, out: *mut u64) -> i64 {
    if clock_id > 1 {
        return EINVAL;
    }
    if let Err(error) = validate_user_range(out as u64, 2 * core::mem::size_of::<u64>()) {
        return error;
    }
    let ns = crate::clock::monotonic_ns();
    let ts: [u64; 2] = if clock_id == 0 {
        match crate::clock::realtime() { Some((sec, nsec)) => [sec, nsec], None => return EOPNOTSUPP }
    } else { [ns / 1_000_000_000, ns % 1_000_000_000] };
    let bytes = unsafe {
        core::slice::from_raw_parts(ts.as_ptr() as *const u8, core::mem::size_of_val(&ts))
    };
    match copy_buffer_to_user(out as *mut u8, bytes) {
        Ok(()) => 0,
        Err(error) => error,
    }
}

fn sys_get_random(buf: *mut u8, len: usize, flags: u64) -> i64 {
    if flags & !1 != 0 {
        return EINVAL;
    }
    if len == 0 {
        return 0;
    }
    let count = len.min(4096);
    if let Err(error) = validate_user_range(buf as u64, count) {
        return error;
    }
    let mut tmp = alloc::vec![0u8; count];
    crate::entropy::fill_bytes(&mut tmp);
    let res = match copy_buffer_to_user(buf, &tmp) {
        Ok(()) => count as i64,
        Err(error) => error,
    };
    for b in &mut tmp {
        unsafe { core::ptr::write_volatile(b, 0) };
    }
    res
}

fn open_flags_from_u32(flags: u32) -> Result<crate::fs::vfs::OpenFlags, i64> {
    let flags = crate::fs::vfs::OpenFlags::from_bits(flags);
    if flags.is_valid() {
        Ok(flags)
    } else {
        Err(EINVAL)
    }
}

fn process_error_to_errno(error: crate::process::ProcessError) -> i64 {
    match error {
        crate::process::ProcessError::NoCurrentProcess => EINVAL,
        crate::process::ProcessError::NoSuchProcess => ENOENT,
        crate::process::ProcessError::NotChild => ECHILD,
        crate::process::ProcessError::NotRunnable => EAGAIN,
        crate::process::ProcessError::SchedulerUnavailable => EAGAIN,
        crate::process::ProcessError::ProcessAlreadyExists => EEXIST,
        crate::process::ProcessError::AddressInUse => EEXIST,
        crate::process::ProcessError::OutOfMemory => ENOMEM,
        crate::process::ProcessError::InvalidFd => EBADF,
        crate::process::ProcessError::FdTableFull => ENFILE,
        crate::process::ProcessError::Busy => EBUSY,
        crate::process::ProcessError::Interrupted => EINTR,
        crate::process::ProcessError::NoAddressSpace
        | crate::process::ProcessError::AddressSpaceCreateFailed
        | crate::process::ProcessError::NoKernelStack
        | crate::process::ProcessError::InvalidUserContext
        | crate::process::ProcessError::ProcessNotPrepared
        | crate::process::ProcessError::InvalidMemoryRange => EINVAL,
    }
}

fn vfs_error_to_errno(error: crate::fs::vfs::VfsError) -> i64 {
    match error {
        crate::fs::vfs::VfsError::NotFound => ENOENT,
        crate::fs::vfs::VfsError::PermissionDenied => EACCES,
        crate::fs::vfs::VfsError::InvalidDescriptor => EBADF,
        crate::fs::vfs::VfsError::AlreadyExists => EEXIST,
        crate::fs::vfs::VfsError::NotADirectory => ENOTDIR,
        crate::fs::vfs::VfsError::IsADirectory => EISDIR,
        crate::fs::vfs::VfsError::DirectoryNotEmpty => ENOTEMPTY,
        crate::fs::vfs::VfsError::FileTooBig => EFBIG,
        crate::fs::vfs::VfsError::InvalidPath => EINVAL,
        crate::fs::vfs::VfsError::Unsupported => EOPNOTSUPP,
        crate::fs::vfs::VfsError::IoError => EIO,
        crate::fs::vfs::VfsError::OutOfMemory => ENOMEM,
        crate::fs::vfs::VfsError::NoSpace => ENOSPC,
        crate::fs::vfs::VfsError::InvalidInput => EINVAL,
        crate::fs::vfs::VfsError::Busy => EBUSY,
        crate::fs::vfs::VfsError::WouldBlock => EAGAIN,
        crate::fs::vfs::VfsError::BrokenPipe => EPIPE,
    }
}

fn ipc_error_to_errno(error: crate::ipc::IpcError) -> i64 {
    match error {
        crate::ipc::IpcError::InvalidTarget => ENOENT,
        crate::ipc::IpcError::MessageTooLarge => EMSGSIZE,
        crate::ipc::IpcError::QueueFull => ENOBUFS,
        crate::ipc::IpcError::NoMessage => EAGAIN,
        crate::ipc::IpcError::Unavailable => EAGAIN,
        crate::ipc::IpcError::AttachmentRequired => EOPNOTSUPP,
    }
}

fn sys_send_message(target_pid: u32, msg: *const u8, len: usize) -> i64 {
    if target_pid == 0 {
        return EINVAL;
    }
    if len == 0 || len > crate::ipc::MAX_MESSAGE_SIZE {
        return EMSGSIZE;
    }

    let data = match copy_buffer_from_user(msg, len) {
        Ok(data) => data,
        Err(error) => return error,
    };
    #[cfg(feature = "boot-smoke-tests")]
    crate::process::pipeline_profile::ipc_copy(crate::process::pipeline_profile::IpcCopy::FromUser, len);
    let sender = match crate::process::with_current_process(|process| process.pid) {
        Some(value) => value,
        None => return EINVAL,
    };
    let target = crate::process::ProcessId(target_pid as u64);
    match crate::ipc::send_bytes(sender, target, &data) {
        Ok(()) => {
            if crate::serial::debug_trace_enabled() {
                syscall_log(format_args!(
                    "[IPC] send from={} to={} len={}\n",
                    sender.0, target.0, len
                ));
            }
            len as i64
        }
        Err(error) => ipc_error_to_errno(error),
    }
}

fn sys_receive_message(msg: *mut u8, len: usize) -> i64 {
    if len == 0 || len > crate::ipc::MAX_MESSAGE_SIZE {
        return EMSGSIZE;
    }
    let pid = match crate::process::with_current_process(|process| process.pid) {
        Some(value) => value,
        None => return EINVAL,
    };
    let mut buffer = [0u8; crate::ipc::MAX_MESSAGE_SIZE];
    let received = match crate::ipc::recv_bytes(pid, &mut buffer[..len]) {
        Ok(received) => received,
        Err(error) => return ipc_error_to_errno(error),
    };
    if let Err(error) = copy_buffer_to_user(msg, &buffer[..received]) {
        return error;
    }
    #[cfg(feature = "boot-smoke-tests")]
    crate::process::pipeline_profile::ipc_copy(crate::process::pipeline_profile::IpcCopy::ToUser, received);
    if crate::serial::debug_trace_enabled() {
        syscall_log(format_args!("[IPC] recv pid={} len={}\n", pid.0, received));
    }
    received as i64
}

/// Как `sys_receive_message`, но дополнительно записывает аутентифицированный
/// ядром pid отправителя в `sender_out`. Позволяет доверенному получателю
/// (компоситору) маршрутизировать сообщения по реальному источнику, а не по
/// полю, которое называет сам недоверенный отправитель.
fn sys_receive_message_from(msg: *mut u8, len: usize, sender_out: *mut u32) -> i64 {
    if len == 0 || len > crate::ipc::MAX_MESSAGE_SIZE {
        return EMSGSIZE;
    }
    if let Err(error) = validate_user_mapping(msg as u64, len, true) {
        return error;
    }
    if let Err(error) = validate_user_mapping(sender_out as u64, core::mem::size_of::<u32>(), true) {
        return error;
    }
    let pid = match crate::process::with_current_process(|process| process.pid) {
        Some(value) => value,
        None => return EINVAL,
    };
    let mut buffer = [0u8; crate::ipc::MAX_MESSAGE_SIZE];
    let (sender, received) = match crate::ipc::recv_bytes_with_sender(pid, &mut buffer[..len]) {
        Ok(pair) => pair,
        Err(error) => return ipc_error_to_errno(error),
    };
    if let Err(error) = copy_buffer_to_user(msg, &buffer[..received]) {
        return error;
    }
    #[cfg(feature = "boot-smoke-tests")]
    crate::process::pipeline_profile::ipc_copy(crate::process::pipeline_profile::IpcCopy::ToUser, received);
    let sender_bytes = (sender.0 as u32).to_le_bytes();
    if let Err(error) = copy_buffer_to_user(sender_out as *mut u8, &sender_bytes) {
        return error;
    }
    if crate::serial::debug_trace_enabled() {
        syscall_log(format_args!(
            "[IPC] recv pid={} from={} len={}\n",
            pid.0, sender.0, received
        ));
    }
    received as i64
}

/// Dunit Userspace ABI v0 capability query. Lets userspace negotiate features
/// explicitly instead of inferring them from a kernel version. `query` selects a
/// field; `arg` is query-specific:
///   0 (VERSION)       -> ABI major version (0 for v0)
///   1 (SYSCALL_COUNT) -> number of defined syscalls
///   2 (HAS_SYSCALL)   -> 1 if syscall number `arg` is defined, else 0
/// Any other `query` returns ENOSYS. Selector values are mirrored by libdunit's
/// `ABI_QUERY_*` constants.
fn sys_abi_query(query: usize, arg: usize) -> i64 {
    const ABI_VERSION: i64 = 0;
    match query {
        0 => ABI_VERSION,
        1 => {
            // Size of the syscall number space (highest defined number + 1).
            // Scan a bounded range and take the MAX so a cfg-gated hole (e.g. the
            // boot-smoke-only SmokeDone=21) can't truncate the count the way a
            // stop-at-first-gap scan would.
            let mut max = 0u64;
            let mut n = 0u64;
            while n < 256 {
                if Syscall::from_u64(n).is_some() {
                    max = n;
                }
                n += 1;
            }
            (max + 1) as i64
        }
        2 => Syscall::from_u64(arg as u64).is_some() as i64,
        _ => ENOSYS,
    }
}

fn sys_get_system_stats(info: *mut SystemStats) -> i64 {
    let process = crate::process::process_stats();
    let (pmm_total, pmm_free) = match crate::memory::pmm::get_pmm() {
        Some(pmm) => (pmm.total_memory() as u64, pmm.available_memory() as u64),
        None => (0, 0),
    };
    let heap = crate::allocator::heap_stats();
    let ipc = crate::ipc::ipc_stats();
    let fs = crate::fs::vfs::root_memfs_stats();
    let net = crate::drivers::net::snapshot();
    let stats = SystemStats {
        process_total: process.total,
        process_prepared: process.prepared,
        process_ready: process.ready,
        process_running: process.running,
        process_blocked: process.blocked,
        process_dead: process.dead,
        process_reaped: process.reaped,
        pmm_total_bytes: pmm_total,
        pmm_free_bytes: pmm_free,
        pmm_used_bytes: pmm_total.saturating_sub(pmm_free),
        heap_total_bytes: heap.total_bytes,
        heap_free_bytes: heap.free_bytes,
        heap_used_bytes: heap.used_bytes,
        heap_free_blocks: heap.free_blocks,
        ipc_queue_count: ipc.queue_count,
        ipc_queued_messages: ipc.queued_messages,
        ipc_shared_regions: ipc.shared_regions,
        ipc_max_queue_messages: ipc.max_queue_messages,
        fs_files: fs.files,
        fs_directories: fs.directories,
        fs_bytes: fs.bytes,
        fs_open_handles: fs.open_handles,
        uptime_ticks: crate::interrupts::timer_ticks(),
        uptime_available: 1,
        // Discovery-only: these counts reflect PCI NIC probing, not a working
        // network stack (there is no packet I/O yet). See drivers::net.
        net_total_nics: net.total_nics as u64,
        net_supported_nics: net.supported_nics as u64,
        net_mmio_ready_nics: net.mmio_ready_nics as u64,
        net_mac_ready_nics: net.mac_ready_nics as u64,
        uptime_hz: crate::clock::TICKS_PER_SECOND,
    };
    let bytes = unsafe {
        core::slice::from_raw_parts(
            &stats as *const SystemStats as *const u8,
            core::mem::size_of::<SystemStats>(),
        )
    };
    if let Err(error) = copy_buffer_to_user(info as *mut u8, bytes) {
        return error;
    }
    0
}

fn sys_get_key() -> i64 {
    if let Some(sc) = crate::drivers::keyboard::read_scancode() {
        sc as i64
    } else {
        -1
    }
}

/// Drain scancodes until one translates to a character (skipping key releases
/// and modifiers), returning that ASCII byte; -1 when the ring is empty. The
/// GUI compositor uses this to forward typed characters to the focused window
/// without each client re-implementing the kernel's scancode keymap.
fn sys_get_char() -> i64 {
    while let Some(sc) = crate::drivers::keyboard::read_scancode() {
        if let Some(ch) = crate::drivers::keyboard::scancode_to_char(sc) {
            return ch as u8 as i64;
        }
    }
    -1
}

/// Pull one raw key transition off the scancode ring with its arrival-time
/// modifier mask, packed into a single non-negative i64 (-1 when the ring is
/// empty). Unlike `sys_get_char` this reports *every* key event (press AND
/// release, modifiers included) so a compositor can implement hotkeys (Super+…)
/// while still receiving the cooked ASCII byte for ordinary typing.
///
/// The driver records extension and modifier state in each queued transition,
/// so delayed drains and E0/payload bytes split across drains retain the same
/// meaning. The public packing is unchanged.
///
/// Packing (bits): `[base:31..24][pressed:16][mods:15..8][ascii:7..0]`.
/// - `base`  = scancode with the release bit masked off (`sc & 0x7F`)
/// - `pressed` = 1 on make, 0 on break (`sc & 0x80 == 0`)
/// - `mods`  = `KEYMOD_*` bitmask (shift/ctrl/alt/super) when this event arrived
/// - `ascii` = cooked byte from the keymap on a plain (non-extended) press, else 0
fn sys_get_key_event() -> i64 {
    let Some(event) = crate::drivers::keyboard::read_key_event() else { return -1; };
    let sc = event.raw;
    let ext = event.extended;
    let pressed = sc & 0x80 == 0;
    let base = sc & 0x7F;
    let mods = event.modifiers;
    let ascii = if pressed && !ext {
        crate::drivers::keyboard::scancode_to_char_with_modifiers(base, mods)
            .map(|c| c as u8)
            .unwrap_or(0)
    } else {
        0
    };

    ((base as i64) << 24) | ((pressed as i64) << 16) | ((mods as i64) << 8) | (ascii as i64)
}

fn sys_get_mouse_pos(x: *mut u32, y: *mut u32) -> i64 {
    if let Err(error) = validate_user_mapping(x as u64, core::mem::size_of::<u32>(), true) {
        return error;
    }
    if let Err(error) = validate_user_mapping(y as u64, core::mem::size_of::<u32>(), true) {
        return error;
    }
    let (mx, my) = crate::input::mouse_position();
    let x_bytes = (mx as u32).to_le_bytes();
    let y_bytes = (my as u32).to_le_bytes();

    if let Err(error) = copy_buffer_to_user(x as *mut u8, &x_bytes) {
        return error;
    }
    if let Err(error) = copy_buffer_to_user(y as *mut u8, &y_bytes) {
        return error;
    }

    0
}


fn spawn_process_from_user(
    path: *const u8,
    path_len: usize,
    extra_env: &[&str],
    explicit_argv: Option<&[String]>,
) -> Result<crate::process::ProcessId, i64> {
    let path = copy_string_from_user_len(path, path_len, MAX_USER_PATH)?;

    let cwd = match crate::process::with_current_process(|process| process.cwd.clone()) {
        Some(value) => value,
        None => return Err(EINVAL),
    };

    let resolved = resolve_exec_path(&cwd, &path)?;

    let data = read_vfs_file(&cwd, &resolved).map_err(vfs_error_to_errno)?;

    if crate::elf::validate_executable(&data).is_err() {
        return Err(EIO);
    }

    // libdunit SpawnProcess path (init + system services): inherit the
    // caller's privilege so init's service tree stays privileged, but a child
    // of an unprivileged process stays unprivileged.
    let privileged = crate::process::current_is_privileged();
    let pid = crate::process::create_user_process_record(resolved.clone(), true, privileged)
        .map_err(process_error_to_errno)?;

    let argv0 = resolved
        .rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(resolved.as_str());
    let default_argv = [String::from(argv0)];
    let argv = explicit_argv.unwrap_or(&default_argv);
    if crate::elf::prepare_process_elf_env_suspended(pid, &data, argv, extra_env).is_err() {
        syscall_log(format_args!(
            "[SPAWN] prepare failed pid={} path={}\n",
            pid.0, resolved
        ));
        let _ = crate::process::autoreap_process(pid, "spawn-prepare-failed");
        return Err(EIO);
    }

    Ok(pid)
}

fn publish_spawn(pid: crate::process::ProcessId) -> i64 {
    match crate::process::mark_process_prepared_as_ready(pid) {
        Ok(()) => {
            syscall_log(format_args!("[SPAWN] ready pid={}\n", pid.0));
            pid.0 as i64
        }
        Err(error) => {
            let _ = crate::process::autoreap_process(pid, "spawn-publish-failed");
            process_error_to_errno(error)
        }
    }
}

fn sys_spawn_process(path: *const u8, path_len: usize) -> i64 {
    match spawn_process_from_user(path, path_len, &[], None) {
        Ok(pid) => publish_spawn(pid),
        Err(error) => error,
    }
}

/// Create a fresh PTY endpoint owned by the calling process (the master/terminal
/// emulator). Returns the pty id (>= 1).
fn sys_pty_create() -> i64 {
    let pid = match crate::process::with_current_process(|process| process.pid) {
        Some(value) => value,
        None => return EINVAL,
    };
    crate::pty::create(pid) as i64
}

/// Spawn `path` as a child and attach it as the slave of pty `id`. Its stdin
/// reads drain the pty's master→slave ring and its stdout/stderr writes feed the
/// slave→master ring (see `sys_read`/`sys_write` routing). `env_ptr`/`env_len`
/// point at an optional NUL-separated block of `KEY=VALUE` entries handed to the
/// child on top of the base exec environment (the terminal uses this to pass its
/// configured `PROMPT` to the shell). Returns the child pid.
/// Bit 63 of block length opts into the sixth argument as argv count. Otherwise
/// r9 is ignored: older syscall5 wrappers did not initialize it. In argv mode,
/// NUL-terminated argv strings precede environment strings, including empty args.
fn sys_pty_spawn(
    path: *const u8,
    path_len: usize,
    id: u32,
    env_ptr: *const u8,
    env_len: usize,
    argv_count: usize,
) -> i64 {
    let master = match crate::process::with_current_process(|process| process.pid) {
        Some(value) => value,
        None => return EINVAL,
    };
    let argv_format = env_len & (1usize << 63) != 0;
    let env_len = env_len & !(1usize << 63);
    let argv_count = if argv_format { argv_count } else { 0 };
    if env_len > MAX_USER_COPY || argv_count > 1024 || (argv_format && argv_count == 0) {
        return EINVAL;
    }
    let bytes = match copy_buffer_from_user(env_ptr, env_len) {
        Ok(bytes) => bytes,
        Err(error) => return error,
    };
    if argv_count > 0 && bytes.last() != Some(&0) { return EINVAL; }
    let mut pieces: Vec<&[u8]> = if bytes.is_empty() { Vec::new() }
        else { bytes.split(|&b| b == 0).collect() };
    if bytes.last() == Some(&0) { pieces.pop(); }
    if argv_count > pieces.len() { return EINVAL; }
    let mut strings: Vec<String> = Vec::new();
    for piece in pieces {
        match core::str::from_utf8(piece) {
            Ok(string) => strings.push(String::from(string)),
            Err(_) => return EINVAL,
        }
    }
    let env_refs: Vec<&str> = strings[argv_count..].iter().map(|s| s.as_str()).collect();
    let argv = if argv_count == 0 { None } else { Some(&strings[..argv_count]) };
    let child = match spawn_process_from_user(path, path_len, &env_refs, argv) {
        Ok(pid) => pid,
        Err(error) => return error,
    };
    let endpoint = match crate::pty::attach_slave(id, master) {
        Some(endpoint) => endpoint,
        None => { let _ = crate::process::autoreap_process(child, "pty-attach-failed"); return EINVAL; }
    };
    if crate::process::with_process_mut(child, |process| { process.bind_terminal(endpoint); Ok(()) }).is_err() {
        let _ = crate::process::autoreap_process(child, "pty-bind-failed"); return EINVAL;
    }
    publish_spawn(child)
}

/// Master side: drain the slave's stdout. Returns bytes read (0 = nothing yet),
/// or `EPIPE` once the slave has exited and its output is fully drained.
fn sys_pty_read(id: u32, buf: *mut u8, count: usize) -> i64 {
    if count == 0 {
        return 0;
    }
    if let Err(error) = validate_user_range(buf as u64, count) {
        return error;
    }
    let master = match crate::process::with_current_process(|process| process.pid) {
        Some(value) => value,
        None => return EINVAL,
    };
    let mut kernel_buf = alloc::vec![0; count.min(crate::pty::PTY_RING_CAP)];
    match crate::pty::master_read(id, master, &mut kernel_buf) {
        Some((0, true)) => EPIPE,
        Some((n, _)) => {
            if let Err(error) = copy_buffer_to_user(buf, &kernel_buf[..n]) {
                return error;
            }
            n as i64
        }
        None => EINVAL,
    }
}

/// Master side: enqueue bytes for the slave's stdin. Returns bytes accepted.
fn sys_pty_write(id: u32, buf: *const u8, count: usize) -> i64 {
    if count == 0 {
        return 0;
    }
    let data = match copy_buffer_from_user(buf, count) {
        Ok(data) => data,
        Err(error) => return error,
    };
    let master = match crate::process::with_current_process(|process| process.pid) {
        Some(value) => value,
        None => return EINVAL,
    };
    match crate::pty::master_write(id, master, &data) {
        Some(n) => n as i64,
        None => EINVAL,
    }
}

/// Master side: destroy the pty. Its slave's next stdin read observes EOF.
fn sys_pty_close(id: u32) -> i64 {
    let master = match crate::process::with_current_process(|process| process.pid) {
        Some(value) => value,
        None => return EINVAL,
    };
    if crate::pty::close(id, master) {
        0
    } else {
        EINVAL
    }
}


fn sys_wait_process(pid: u32, status: *mut WaitStatus) -> i64 {
    if let Err(error) = validate_user_mapping(status as u64, core::mem::size_of::<WaitStatus>(), true) {
        return error;
    }
    let wait_record = match crate::process::wait_for_child(crate::process::ProcessId(pid as u64)) {
        Ok(record) => record,
        Err(error) => return process_error_to_errno(error),
    };
    let wait_status = WaitStatus {
        kind: wait_record.kind,
        code: wait_record.code,
    };
    syscall_log(format_args!(
        "[WAIT] pid={} kind={} code={}\n",
        wait_record.pid.0, wait_status.kind, wait_status.code
    ));
    let bytes = unsafe {
        core::slice::from_raw_parts(
            &wait_status as *const WaitStatus as *const u8,
            core::mem::size_of::<WaitStatus>(),
        )
    };

    if let Err(error) = copy_buffer_to_user(status as *mut u8, bytes) {
        return error;
    }

    wait_record.pid.0 as i64
}

fn sys_getcwd(buf: *mut u8, len: usize) -> i64 {
    if len == 0 {
        return EINVAL;
    }

    let cwd = match crate::process::with_current_process(|process| process.cwd.clone()) {
        Some(value) => value,
        None => return EINVAL,
    };

    if cwd.len() >= len {
        return ENAMETOOLONG;
    }

    if let Err(error) = copy_buffer_to_user(buf, cwd.as_bytes()) {
        return error;
    }
    if let Err(error) = copy_buffer_to_user(unsafe { buf.add(cwd.len()) }, &[0]) {
        return error;
    }

    cwd.len() as i64
}

fn sys_yield() -> i64 {
    let current_pid = crate::process::current_tid()
        .map(|tid| crate::process::ProcessId(tid.0))
        .unwrap_or(crate::process::ProcessId(0));
    match crate::process::scheduler::pick_next_candidate_excluding(current_pid) {
        Some(pid) => match crate::process::save_current_user_context_for_yield(pid) {
            Ok(_) => USER_CONTEXT_RETURN_MAGIC,
            Err(error) => process_error_to_errno(error),
        },
        None => match crate::process::save_current_user_context_for_yield(current_pid) {
            Ok(_) => USER_CONTEXT_RETURN_MAGIC,
            Err(error) => process_error_to_errno(error),
        },
    }
}

fn sys_thread_create(entry: u64, stack_top: u64, arg: u64) -> i64 {
    if stack_top < 8 || stack_top & 15 != 0 {
        return EINVAL;
    }
    let return_slot = stack_top - 8;
    if let Err(error) = validate_user_mapping(return_slot, 8, true) {
        return error;
    }
    if let Err(error) = validate_user_mapping(entry, 1, false) {
        return error;
    }
    match user_memory::with_mapping(entry,1,false,|mapping|Ok(mapping.executable())) {
        Ok(true)=>{},Ok(false)=>return EACCES,Err(error)=>return error,
    }
    if let Err(error)=copy_buffer_to_user(return_slot as *mut u8,&0u64.to_le_bytes()) {return error;}
    match crate::process::create_user_thread(entry, return_slot, arg) {
        Ok(tid) => {
            // A thread entry has the regular x86_64 call-frame alignment.
            // Returning without ThreadExit faults only this thread.
            tid.0 as i64
        }
        Err(error) => process_error_to_errno(error),
    }
}

fn sys_thread_join(tid: u64, status: *mut WaitStatus) -> i64 {
    if tid == 0 {
        return EINVAL;
    }
    if let Err(error) =
        validate_user_mapping(status as u64, core::mem::size_of::<WaitStatus>(), true)
    {
        return error;
    }
    let exit = match crate::process::wait_thread(crate::process::ThreadId(tid)) {
        Ok(exit) => exit,
        Err(error) => return process_error_to_errno(error),
    };
    let result = WaitStatus {
        kind: exit.kind_code(),
        code: exit.exit_code(),
    };
    let bytes=unsafe {core::slice::from_raw_parts(&result as *const WaitStatus as *const u8,core::mem::size_of::<WaitStatus>())};
    if let Err(error)=copy_buffer_to_user(status as *mut u8,bytes) {return error;}
    syscall_log!("[THREAD] joined tid={} kind={} code={}\r\n", tid, result.kind, result.code);
    tid as i64
}

fn sys_chdir(path: *const u8, path_len: usize) -> i64 {
    let path = match copy_string_from_user_len(path, path_len, MAX_USER_PATH) {
        Ok(path) => path,
        Err(error) => return error,
    };

    let cwd = match crate::process::with_current_process(|process| process.cwd.clone()) {
        Some(value) => value,
        None => return EINVAL,
    };

    let normalized = match resolve_directory_path(&cwd, &path) {
        Ok(path) => path,
        Err(error) => return error,
    };

    crate::process::with_current_process_mut(|process| {
            process.cwd = normalized;
            0
        }).unwrap_or(EINVAL)
}

fn sys_get_pid() -> i64 {
    crate::process::with_current_process(|process| process.pid.0 as i64)
        .unwrap_or(0)
}

fn sys_kill_process(pid: u32) -> i64 {
    if pid == 0 {
        return EINVAL;
    }
    // Authorization: a privileged process may kill anything; an unprivileged one
    // may kill only its own children. Without this any process could terminate
    // gui_server, the shell or a sibling by guessing its (small sequential) pid.
    if !crate::process::current_may_kill(crate::process::ProcessId(pid as u64)) {
        return EPERM;
    }
    match crate::process::kill_process(crate::process::ProcessId(pid as u64), -9) {
        Ok(true) => USER_CONTEXT_RETURN_MAGIC,
        Ok(false) => 0,
        Err(error) => process_error_to_errno(error),
    }
}

fn resolve_exec_path(cwd: &str, path: &str) -> Result<String, i64> {
    let normalized = crate::fs::vfs::normalize_path(path, cwd).map_err(vfs_error_to_errno)?;
    let stat = crate::fs::vfs::stat_path(&normalized).map_err(vfs_error_to_errno)?;
    if stat.file_type == crate::fs::vfs::FileType::Directory {
        return Err(EISDIR);
    }
    Ok(normalized)
}

fn resolve_directory_path(cwd: &str, path: &str) -> Result<String, i64> {
    let normalized = crate::fs::vfs::normalize_path(path, cwd).map_err(vfs_error_to_errno)?;
    if crate::fs::vfs::stat_path(&normalized).map_err(vfs_error_to_errno)?.file_type
        != crate::fs::vfs::FileType::Directory
    {
        return Err(ENOTDIR);
    }
    Ok(normalized)
}

fn sys_sleep(ms: u64) -> i64 {
    if ms == 0 {
        return 0;
    }

    let deadline_ns = crate::clock::Deadline::after_ms(ms).at_ns();
    match crate::process::block_current(None, Some(deadline_ns), None) {
        Ok(()) => USER_CONTEXT_RETURN_MAGIC,
        Err(error) => process_error_to_errno(error),
    }
}

/// Wait for an IPC event addressed to this process, with optional timeout.
/// Zero timeout means no deadline. The caller rechecks the queue on wake.
fn sys_wait_event(timeout_ms: u64) -> i64 {
    let Some(pid) = crate::process::with_current_process(|process| process.pid) else {
        return EINVAL;
    };
    let checkpoint = crate::process::wait_checkpoint();
    if crate::ipc::has_messages(pid) {
        return 0;
    }
    let deadline_ns = (timeout_ms != 0).then(|| crate::clock::Deadline::after_ms(timeout_ms).at_ns());
    match crate::process::block_current(Some(pid), deadline_ns, Some(checkpoint)) {
        Ok(()) => USER_CONTEXT_RETURN_MAGIC,
        Err(error) => process_error_to_errno(error),
    }
}

/// Dunit-native futex wait. Parks the caller iff the u32 at `addr` still equals
/// `expected`, keyed by (owning process, user vaddr). `timeout_ms == 0` means no
/// deadline. Returns EAGAIN on value mismatch, EFAULT if the word is unmapped.
fn sys_futex_wait(addr: u64, expected: u64, timeout_ms: u64) -> i64 {
    if addr % 4 != 0 || !is_valid_user_pointer(addr, 4) {
        return EINVAL;
    }
    let deadline_ns = (timeout_ms != 0).then(|| crate::clock::Deadline::after_ms(timeout_ms).at_ns());
    match crate::process::futex_wait(addr, expected as u32, deadline_ns) {
        Ok(crate::process::FutexWaitOutcome::Parked) => USER_CONTEXT_RETURN_MAGIC,
        Ok(crate::process::FutexWaitOutcome::ValueMismatch) => EAGAIN,
        Err(crate::process::ProcessError::InvalidMemoryRange) => EFAULT,
        Err(error) => process_error_to_errno(error),
    }
}

/// Wake up to `count` futex waiters on `addr`. `count == 0` wakes all waiters.
fn sys_futex_wake(addr: u64, count: u64) -> i64 {
    if addr % 4 != 0 || !is_valid_user_pointer(addr, 4) {
        return EINVAL;
    }
    crate::process::futex_wake(addr, count as usize) as i64
}

fn sys_debug_log(code: u64, _arg: u64) -> i64 {
    match code {
        #[cfg(feature = "boot-smoke-tests")]
        5 => crate::cpu::reschedule::debug_log(),
        #[cfg(feature = "boot-smoke-tests")]
        6 => crate::cpu::index() as i64,
        #[cfg(feature = "boot-smoke-tests")]
        7 => crate::process::scheduler_profile::begin(),
        #[cfg(feature = "boot-smoke-tests")]
        8 => crate::process::scheduler_profile::report(),
        #[cfg(feature = "boot-smoke-tests")]
        9 => crate::process::scheduler_profile::begin_pipeline(),
        #[cfg(feature = "boot-smoke-tests")]
        10 => crate::process::pipeline_profile::report_rss(),
        #[cfg(feature = "boot-smoke-tests")]
        11 => crate::cpu::timer_irq_count(_arg).map_or(EINVAL, |count| count as i64),
        #[cfg(all(feature = "boot-smoke-tests", target_os = "none"))]
        12 => crate::ipc::profile::begin(),
        #[cfg(all(feature = "boot-smoke-tests", target_os = "none"))]
        13 => crate::ipc::profile::report(),
        #[cfg(feature = "boot-smoke-tests")]
        1 => {
            syscall_log!("[SYSCALL-TEST] userspace syscall OK\r\n");
            SYSCALL_SMOKE_OK.store(true, Ordering::SeqCst);
            0
        }
        #[cfg(feature = "boot-smoke-tests")]
        2 => {
            if user_fs_smoke_readback_ok() {
                SYSCALL_FS_SMOKE_OK.store(true, Ordering::SeqCst);
            }
            0
        }
        #[cfg(feature = "boot-smoke-tests")]
        3 => {
            SYSCALL_FS_SMOKE_OK.store(true, Ordering::SeqCst);
            SYSCALL_FS_SEMANTICS_OK.store(true, Ordering::SeqCst);
            0
        }
        #[cfg(feature = "boot-smoke-tests")]
        4 => {
            syscall_log!("[SYSCALL-FS-SEMANTICS-TEST] failed in userspace payload\r\n");
            0
        }
        _ => {
            syscall_log!("[SYSCALL] debug log code={}\r\n", code);
            0
        }
    }
}

#[cfg(feature = "boot-smoke-tests")]
fn sys_smoke_done(exit_code: i32) -> i64 {
    if let Some(pid) = crate::process::request_current_user_exit(exit_code) {
        syscall_log!(
            "[PROCESS-RUN] legacy smoke exit pid={} code={}\r\n",
            pid.0,
            exit_code
        );
        return USER_CONTEXT_RETURN_MAGIC;
    }

    if SYSCALL_SMOKE_OK.load(Ordering::SeqCst) {
        syscall_log!("[SYSCALL-TEST] userspace returned after syscall\r\n");
    } else {
        syscall_log!("[SYSCALL-TEST] smoke done before debug log\r\n");
    }

    USER_CONTEXT_RETURN_MAGIC
}

#[cfg(feature = "boot-smoke-tests")]
pub fn run_userspace_syscall_smoke() -> bool {
    SYSCALL_SMOKE_OK.store(false, Ordering::SeqCst);
    SYSCALL_FS_SMOKE_OK.store(false, Ordering::SeqCst);
    SYSCALL_FS_SEMANTICS_OK.store(false, Ordering::SeqCst);

    let entry = user_syscall_smoke_entry as *const () as usize;
    let stack_top = unsafe {
        let stack_base = USER_SMOKE_STACK.0.get() as *mut u8;
        stack_base.add(core::mem::size_of::<UserSmokeStack>()) as usize
    };

    unsafe {
        for offset in [0usize, 4096, 8192] {
            if crate::memory::vmm::mark_active_mapping_user(
                crate::memory::vmm::VirtualAddress::from_usize(entry + offset),
            )
            .is_err()
            {
                syscall_log!("[SYSCALL-TEST] failed to mark smoke entry user-accessible\r\n");
                return false;
            }
        }
        if crate::memory::vmm::mark_active_mapping_user(
            crate::memory::vmm::VirtualAddress::from_usize(stack_top - 1),
        )
        .is_err()
        {
            syscall_log!("[SYSCALL-TEST] failed to mark smoke stack user-accessible\r\n");
            return false;
        }
        if prepare_user_fs_smoke_page().is_err() {
            syscall_log!("[SYSCALL-FS-TEST] failed to prepare user smoke page\r\n");
            return false;
        }

        crate::hal::run_user_syscall_smoke(entry as u64, stack_top as u64);
    }

    let ok = SYSCALL_SMOKE_OK.load(Ordering::SeqCst);
    let fs_ok = SYSCALL_FS_SMOKE_OK.load(Ordering::SeqCst);
    let semantics_ok = SYSCALL_FS_SEMANTICS_OK.load(Ordering::SeqCst);
    if ok {
        syscall_log!("[SYSCALL-TEST] kernel resumed after userspace smoke\r\n");
    } else {
        syscall_log!("[SYSCALL-TEST] kernel resumed without OK marker\r\n");
    }
    if fs_ok {
        syscall_log!("[SYSCALL-FS-TEST] OK\r\n");
    } else {
        syscall_log!("[SYSCALL-FS-TEST] failed\r\n");
    }
    if semantics_ok {
        syscall_log!("[SYSCALL-FS-SEMANTICS-TEST] OK\r\n");
    } else {
        syscall_log!("[SYSCALL-FS-SEMANTICS-TEST] failed\r\n");
    }
    ok && fs_ok && semantics_ok
}

#[cfg(feature = "boot-smoke-tests")]
extern "C" fn user_syscall_smoke_entry() -> ! {
    unsafe {
        core::arch::asm!(
            "mov rax, 20",
            "mov rdi, 1",
            "syscall",

            // stdio stdout smoke path
            "mov rax, 4",
            "mov rdi, 1",
            "mov rsi, {stdout_buf}",
            "mov rdx, {stdout_len}",
            "syscall",
            "cmp rax, {stdout_len}",
            "jne 9f",

            // create/write/read/close success path
            "mov rax, 5",
            "mov rdi, {path}",
            "mov rsi, {path_len}",
            "mov rdx, {write_create_trunc}",
            "syscall",
            "test rax, rax",
            "js 9f",
            "mov r12, rax",
            "mov rax, 4",
            "mov rdi, r12",
            "mov rsi, {write_buf}",
            "mov rdx, {data_len}",
            "syscall",
            "cmp rax, {data_len}",
            "jne 9f",
            "mov rax, 6",
            "mov rdi, r12",
            "syscall",
            "test rax, rax",
            "js 9f",
            "mov rax, 5",
            "mov rdi, {path}",
            "mov rsi, {path_len}",
            "mov rdx, {read}",
            "syscall",
            "test rax, rax",
            "js 9f",
            "mov r12, rax",
            "mov rax, 3",
            "mov rdi, r12",
            "mov rsi, {read_buf}",
            "mov rdx, {data_len}",
            "syscall",
            "cmp rax, {data_len}",
            "jne 9f",
            "mov rax, 6",
            "mov rdi, r12",
            "syscall",
            "mov r14, {read_buf}",
            "cmp byte ptr [r14], 104",
            "jne 9f",
            "cmp byte ptr [r14 + 1], 101",
            "jne 9f",
            "cmp byte ptr [r14 + 2], 108",
            "jne 9f",
            "cmp byte ptr [r14 + 3], 108",
            "jne 9f",
            "cmp byte ptr [r14 + 4], 111",
            "jne 9f",

            // read from write-only must fail
            "mov rax, 5",
            "mov rdi, {path}",
            "mov rsi, {path_len}",
            "mov rdx, {write}",
            "syscall",
            "test rax, rax",
            "js 9f",
            "mov r12, rax",
            "mov rax, 3",
            "mov rdi, r12",
            "mov rsi, {read_buf}",
            "mov rdx, 1",
            "syscall",
            "test rax, rax",
            "jns 9f",
            "mov rax, 6",
            "mov rdi, r12",
            "syscall",

            // write to read-only must fail
            "mov rax, 5",
            "mov rdi, {path}",
            "mov rsi, {path_len}",
            "mov rdx, {read}",
            "syscall",
            "test rax, rax",
            "js 9f",
            "mov r12, rax",
            "mov rax, 4",
            "mov rdi, r12",
            "mov rsi, {write_buf}",
            "mov rdx, 1",
            "syscall",
            "test rax, rax",
            "jns 9f",
            "mov rax, 6",
            "mov rdi, r12",
            "syscall",

            // truncate clears old content
            "mov rax, 5",
            "mov rdi, {path}",
            "mov rsi, {path_len}",
            "mov rdx, {write_trunc}",
            "syscall",
            "test rax, rax",
            "js 9f",
            "mov r12, rax",
            "mov rax, 6",
            "mov rdi, r12",
            "syscall",
            "mov rax, 5",
            "mov rdi, {path}",
            "mov rsi, {path_len}",
            "mov rdx, {read}",
            "syscall",
            "test rax, rax",
            "js 9f",
            "mov r12, rax",
            "mov rax, 3",
            "mov rdi, r12",
            "mov rsi, {read_buf}",
            "mov rdx, {data_len}",
            "syscall",
            "test rax, rax",
            "jne 9f",
            "mov rax, 6",
            "mov rdi, r12",
            "syscall",

            // append writes at EOF on every write
            "mov rax, 5",
            "mov rdi, {path}",
            "mov rsi, {path_len}",
            "mov rdx, {write_create_trunc}",
            "syscall",
            "test rax, rax",
            "js 9f",
            "mov r12, rax",
            "mov rax, 4",
            "mov rdi, r12",
            "mov rsi, {append_a}",
            "mov rdx, 1",
            "syscall",
            "cmp rax, 1",
            "jne 9f",
            "mov rax, 6",
            "mov rdi, r12",
            "syscall",
            "mov rax, 5",
            "mov rdi, {path}",
            "mov rsi, {path_len}",
            "mov rdx, {write_append}",
            "syscall",
            "test rax, rax",
            "js 9f",
            "mov r12, rax",
            "mov rax, 4",
            "mov rdi, r12",
            "mov rsi, {append_b}",
            "mov rdx, 1",
            "syscall",
            "cmp rax, 1",
            "jne 9f",
            "mov rax, 6",
            "mov rdi, r12",
            "syscall",
            "mov rax, 5",
            "mov rdi, {path}",
            "mov rsi, {path_len}",
            "mov rdx, {read}",
            "syscall",
            "test rax, rax",
            "js 9f",
            "mov r12, rax",
            "mov rax, 3",
            "mov rdi, r12",
            "mov rsi, {read_buf}",
            "mov rdx, 2",
            "syscall",
            "cmp rax, 2",
            "jne 9f",
            "mov rax, 6",
            "mov rdi, r12",
            "syscall",
            "mov r14, {read_buf}",
            "cmp byte ptr [r14], 65",
            "jne 9f",
            "cmp byte ptr [r14 + 1], 66",
            "jne 9f",

            // invalid close must fail
            "mov rax, 6",
            "mov rdi, 999",
            "syscall",
            "test rax, rax",
            "jns 9f",

            "mov rax, 20",
            "mov rdi, 3",
            "syscall",
            "jmp 8f",
            "9:",
            "mov rax, 20",
            "mov rdi, 4",
            "syscall",
            "8:",
            "mov rax, 21",
            "syscall",
            "2:",
            "pause",
            "jmp 2b",
            path = const SMOKE_USER_PATH,
            path_len = const SMOKE_FS_PATH.len(),
            write_buf = const SMOKE_USER_WRITE,
            read_buf = const SMOKE_USER_READ,
            data_len = const SMOKE_FS_DATA.len(),
            append_a = const SMOKE_USER_APPEND_A,
            append_b = const SMOKE_USER_APPEND_B,
            stdout_buf = const SMOKE_USER_STDOUT,
            stdout_len = const SMOKE_STDOUT_DATA.len(),
            read = const crate::fs::vfs::OpenFlags::READ.bits(),
            write = const crate::fs::vfs::OpenFlags::WRITE.bits(),
            write_trunc = const (crate::fs::vfs::OpenFlags::WRITE.bits()
                | crate::fs::vfs::OpenFlags::TRUNC.bits()),
            write_append = const (crate::fs::vfs::OpenFlags::WRITE.bits()
                | crate::fs::vfs::OpenFlags::APPEND.bits()),
            write_create_trunc = const (crate::fs::vfs::OpenFlags::WRITE.bits()
                | crate::fs::vfs::OpenFlags::CREATE.bits()
                | crate::fs::vfs::OpenFlags::TRUNC.bits()),
            options(noreturn)
        );
    }
}

#[cfg(feature = "boot-smoke-tests")]
unsafe fn prepare_user_fs_smoke_page() -> Result<(), ()> {
    let hhdm = crate::memory::vmm::get_hhdm_offset() as usize;
    if hhdm == 0 {
        return Err(());
    }

    let pmm = crate::memory::pmm::get_pmm().ok_or(())?;
    let page_frame = pmm.alloc_frame().ok_or(())?.as_usize();
    let page = (page_frame + hhdm) as *mut u8;

    core::ptr::write_bytes(page, 0, 4096);
    core::ptr::copy_nonoverlapping(SMOKE_FS_PATH.as_ptr(), page.add(0), SMOKE_FS_PATH.len());
    core::ptr::copy_nonoverlapping(SMOKE_FS_DATA.as_ptr(), page.add(64), SMOKE_FS_DATA.len());
    core::ptr::copy_nonoverlapping(SMOKE_APPEND_A.as_ptr(), page.add(192), SMOKE_APPEND_A.len());
    core::ptr::copy_nonoverlapping(SMOKE_APPEND_B.as_ptr(), page.add(256), SMOKE_APPEND_B.len());
    core::ptr::copy_nonoverlapping(
        SMOKE_STDOUT_DATA.as_ptr(),
        page.add(320),
        SMOKE_STDOUT_DATA.len(),
    );

    crate::memory::vmm::map_active_user_frame(
        crate::memory::vmm::VirtualAddress::from_usize(SMOKE_USER_PAGE),
        crate::memory::pmm::PhysicalAddress(page_frame),
        crate::memory::vmm::PageFlags::WRITABLE,
    )
    .map_err(|_| ())?;
    Ok(())
}

#[cfg(feature = "boot-smoke-tests")]
fn user_fs_smoke_readback_ok() -> bool {
    for (offset, expected) in SMOKE_FS_DATA.iter().enumerate() {
        let actual = unsafe { core::ptr::read_volatile((SMOKE_USER_READ + offset) as *const u8) };
        if actual != *expected {
            syscall_log!(
                "[SYSCALL-FS-TEST] readback mismatch at {}: got {}, expected {}\r\n",
                offset,
                actual,
                expected
            );
            return false;
        }
    }
    true
}
