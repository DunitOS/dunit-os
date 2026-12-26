//! Actual AArch64 lower/EL1 exception register image; not an x86 FXSAVE
//! buffer or a general ARM scheduler/task. The vector assembly owns its
//! existing 832-byte stack layout.
#[cfg(any(feature = "arm-el0-probe", test))]
use crate::task_context::{UserControlContext, UserLocation};
use core::mem::offset_of;

#[repr(C, align(16))]
pub(crate) struct ExceptionFrame {
    pub(crate) x: [u64; 31],
    pub(crate) sp_el0: u64,
    pub(crate) elr: u64,
    pub(crate) spsr: u64,
    pub(crate) esr: u64,
    pub(crate) far: u64,
    fpcr: u64,
    fpsr: u64,
    simd: [[u64; 2]; 32],
    tpidr_el0: u64,
    tpidrro_el0: u64,
}
const _: () = {
    assert!(core::mem::size_of::<ExceptionFrame>() == 832);
    assert!(offset_of!(ExceptionFrame, sp_el0) == 248);
    assert!(offset_of!(ExceptionFrame, elr) == 256);
    assert!(offset_of!(ExceptionFrame, spsr) == 264);
    assert!(offset_of!(ExceptionFrame, esr) == 272);
    assert!(offset_of!(ExceptionFrame, far) == 280);
    assert!(offset_of!(ExceptionFrame, fpcr) == 288);
    assert!(offset_of!(ExceptionFrame, fpsr) == 296);
    assert!(offset_of!(ExceptionFrame, simd) == 304);
    assert!(offset_of!(ExceptionFrame, tpidr_el0) == 816);
    assert!(offset_of!(ExceptionFrame, tpidrro_el0) == 824);
};

#[cfg(any(feature = "arm-el0-probe", test))]
impl UserControlContext for ExceptionFrame {
    fn location(&self) -> UserLocation {
        UserLocation::new(self.elr, self.sp_el0)
    }
    fn set_location(&mut self, location: UserLocation) {
        self.elr = location.pc;
        self.sp_el0 = location.sp;
    }
    fn set_result_bits(&mut self, bits: u64) {
        self.x[0] = bits;
    }
}

#[cfg(any(feature = "arm-el0-probe", test))]
impl ExceptionFrame {
    /// Start with zeroed architectural registers, no leaked kernel pointers.
    /// The caller validates page mappings and the exact ELF entry/stack.
    pub(crate) fn new_user(entry: usize, stack: usize, args: [u64; 6]) -> Self {
        let mut x = [0; 31];
        x[..6].copy_from_slice(&args);
        let mut frame = Self {
            x,
            sp_el0: 0,
            elr: 0,
            spsr: 0x340,
            esr: 0,
            far: 0,
            fpcr: 0,
            fpsr: 0,
            simd: [[0; 2]; 32],
            tpidr_el0: 0,
            tpidrro_el0: 0,
        };
        frame.set_location(UserLocation::new(entry as u64, stack as u64));
        frame
    }
}

#[cfg(feature = "arm-el0-probe")]
impl ExceptionFrame {
    /// Qualification-only witness of the actual user-side work loop in a
    /// captured timer frame. Check real architectural GPRs, vector lanes
    /// and TLS rather than infer preservation solely from the trap count.
    pub(crate) fn switch_register_witness(&self, seed: u64) -> bool {
        let remaining = self.x[20];
        let completed = self.x[21];
        let total = self.x[22];
        let progress = remaining.checked_add(completed);
        seed != 0
            && self.x[19] == seed
            && remaining > 0
            && remaining < total
            && completed > 0
            && completed <= total
            && (progress == Some(total) || progress == total.checked_add(1))
            && self.simd[8] == [seed, seed]
            && self.simd[9] == [!seed, !seed]
            && self.tpidr_el0 == seed
    }
}
