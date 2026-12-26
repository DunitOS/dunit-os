//! Native register envelope shared by x86_64 and AArch64. A decoded number
//! is not a permission, task identity, or guarantee a service is implemented.
#[allow(dead_code)] // A private ARM fixture consumes only a few ABI constants.
#[path = "native_syscall_numbers.rs"]
pub(crate) mod numbers;
use numbers::Syscall;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NativeCall {
    number: u64,
    args: [u64; 6],
}
impl NativeCall {
    pub(crate) const fn new(number: u64, args: [u64; 6]) -> Self {
        Self { number, args }
    }
    pub(crate) const fn number(self) -> u64 {
        self.number
    }
    pub(crate) const fn args(self) -> [u64; 6] {
        self.args
    }
    pub(crate) fn decode(self) -> Option<Syscall> {
        Syscall::from_u64(self.number)
    }
}

/// Captured native call-site metadata, never a restart authorization. A real
/// wait invocation still requires its existing scheduler-owned invocation ID.
/// Keep original args separate from the architectural result register.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CallSite {
    pub call: NativeCall,
    pub instruction_pc: u64,
    pub resume_pc: u64,
    pub stack: u64,
}
impl CallSite {
    /// Existing x86 scheduler-saved restart context: RIP is the SYSCALL
    /// instruction, RCX is its architecturally captured continuation, and
    /// RAX still contains the original call number. No user identity is
    /// inferred here and no additional x86 admission rule is introduced.
    #[cfg(any(test, target_arch = "x86_64"))]
    pub(crate) fn x86_restart(call: NativeCall, rip: u64, rcx: u64, rsp: u64) -> Option<Self> {
        if rip.checked_add(2) != Some(rcx) {
            return None;
        }
        Some(Self {
            call,
            instruction_pc: rip,
            resume_pc: rcx,
            stack: rsp,
        })
    }

    /// The lower-AArch64 vector captured SVC #0 from EL0t. ELR points to its
    /// continuation (not the trap instruction), x8 is the native number and
    /// x0..x5 are the arguments. Require the 32-bit instruction syndrome and
    /// proper A64 PC/SP alignment. The owned user root and actual task/trap
    /// admission remain the caller's responsibility. The private fixture
    /// resumes only at ELR; this helper does not implement ARM restart.
    #[cfg(any(test, target_arch = "aarch64"))]
    pub(crate) fn arm_svc(esr: u64, spsr: u64, elr: u64, sp: u64, x: &[u64; 31]) -> Option<Self> {
        const SVC_A64: u64 = 0x15;
        if (esr >> 26) & 0x3f != SVC_A64
            || esr & (1 << 25) == 0
            || esr & 0xffff != 0
            || spsr & 0x1f != 0
            || elr & 3 != 0
            || sp & 15 != 0
        {
            return None;
        }
        let instruction_pc = elr.checked_sub(4)?;
        Some(Self {
            call: NativeCall::new(x[8], [x[0], x[1], x[2], x[3], x[4], x[5]]),
            instruction_pc,
            resume_pc: elr,
            stack: sp,
        })
    }
}
