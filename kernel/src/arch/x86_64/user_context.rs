//! x86_64 task register image, hardware interrupt frame and FXSAVE buffer.
//! Keep the exact existing layouts consumed by the Rust-owned entry assembly.
//! Scheduler and lease admission remain in `process`.
use crate::task_context::{UserControlContext, UserLocation};
use core::cell::UnsafeCell;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct CpuContext {
    pub rax: u64,
    pub rbx: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub rbp: u64,
    pub rsp: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rip: u64,
    pub rflags: u64,
}

impl CpuContext {
    pub const fn new() -> Self {
        Self {
            rax: 0,
            rbx: 0,
            rcx: 0,
            rdx: 0,
            rsi: 0,
            rdi: 0,
            rbp: 0,
            rsp: 0,
            r8: 0,
            r9: 0,
            r10: 0,
            r11: 0,
            r12: 0,
            r13: 0,
            r14: 0,
            r15: 0,
            rip: 0,
            rflags: 0,
        }
    }
}

#[repr(C)]
#[derive(Default)]
pub struct InterruptFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub int_no: u64,
    pub err_code: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

impl UserControlContext for CpuContext {
    fn location(&self) -> UserLocation {
        UserLocation::new(self.rip, self.rsp)
    }
    fn set_location(&mut self, location: UserLocation) {
        self.rip = location.pc;
        self.rsp = location.sp;
    }
    fn set_result_bits(&mut self, bits: u64) {
        self.rax = bits;
    }
}

impl CpuContext {
    /// Snapshot a *user* interrupt frame once the caller has checked its
    /// privilege level and execution lease. Do not copy the hardware error
    /// word or segment selectors into the saved process's register image.
    pub(crate) fn from_interrupt(frame: &InterruptFrame) -> Self {
        Self {
            rax: frame.rax,
            rbx: frame.rbx,
            rcx: frame.rcx,
            rdx: frame.rdx,
            rsi: frame.rsi,
            rdi: frame.rdi,
            rbp: frame.rbp,
            rsp: frame.rsp,
            r8: frame.r8,
            r9: frame.r9,
            r10: frame.r10,
            r11: frame.r11,
            r12: frame.r12,
            r13: frame.r13,
            r14: frame.r14,
            r15: frame.r15,
            rip: frame.rip,
            rflags: frame.rflags,
        }
    }
}

#[repr(C, align(16))]
pub struct FpuState(UnsafeCell<[u8; 512]>);
// The dispatch lease exclusively admits the owning user task while running;
// the signal paths already hold that execution ownership. Arc pins storage
// lifetime, not concurrent mutable access. Every operation on contents below
// remains unsafe, and ARM64 SIMD state has its own architecture image.
unsafe impl Sync for FpuState {}
impl FpuState {
    const fn initial_bytes() -> [u8; 512] {
        let mut bytes = [0; 512];
        // FINIT: x87 control word / MXCSR, all other registers cleared.
        bytes[0] = 0x7f;
        bytes[1] = 0x03;
        bytes[24] = 0x80;
        bytes[25] = 0x1f;
        bytes
    }
    pub const fn new() -> Self {
        Self(UnsafeCell::new(Self::initial_bytes()))
    }
    /// Storage must remain pinned by the caller until HAL returns. Mutating
    /// the pointee requires the existing exclusive execution ownership.
    pub(crate) fn as_mut_ptr(&self) -> *mut u8 {
        self.0.get().cast()
    }
    /// Caller exclusively owns the stopped or running task's FPU image.
    pub(crate) unsafe fn snapshot(&self) -> [u8; 512] {
        self.0.get().read()
    }
    /// Same ownership requirement as snapshot. Byte format is x86 FXSAVE.
    pub(crate) unsafe fn replace(&self, bytes: &[u8; 512]) {
        self.0.get().write(*bytes);
    }
    /// Same ownership requirement as snapshot; restore the original FINIT image.
    pub(crate) unsafe fn reset(&self) {
        self.0.get().write(Self::initial_bytes());
    }
}
const _: () = {
    assert!(core::mem::size_of::<CpuContext>() == 144);
    assert!(core::mem::size_of::<InterruptFrame>() == 176);
    assert!(core::mem::size_of::<FpuState>() == 512 && core::mem::align_of::<FpuState>() == 16);
};
