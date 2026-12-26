//! Register mapping for the AArch64 native Dunit syscall ABI.
//!
//! x8 = existing syscall number; x0..x5 = six arguments; SVC immediate = 0;
//! x0 = signed return word (negative ABI errno on failure). The EL0 exception
//! path must restore the non-result caller context. Conservatively list the
//! argument registers and x8 as clobbers, rather than assuming an optimizer can
//! keep their previous values across a syscall. No memory/preserves_flags
//! promises: a native syscall may access memory and change the execution state.

#[inline(always)]
fn invoke(num: usize, args: [usize; 6]) -> isize {
    let mut result = args[0];
    unsafe {
        core::arch::asm!(
            "svc #0",
            inout("x0") result,
            inlateout("x1") args[1] => _,
            inlateout("x2") args[2] => _,
            inlateout("x3") args[3] => _,
            inlateout("x4") args[4] => _,
            inlateout("x5") args[5] => _,
            inlateout("x8") num => _,
            options(nostack)
        );
    }
    result as isize
}

#[inline(always)]
pub fn syscall0(num: usize) -> isize {
    invoke(num, [0; 6])
}

#[inline(always)]
pub fn syscall1(num: usize, a1: usize) -> isize {
    invoke(num, [a1, 0, 0, 0, 0, 0])
}

#[inline(always)]
pub fn syscall2(num: usize, a1: usize, a2: usize) -> isize {
    invoke(num, [a1, a2, 0, 0, 0, 0])
}

#[inline(always)]
pub fn syscall3(num: usize, a1: usize, a2: usize, a3: usize) -> isize {
    invoke(num, [a1, a2, a3, 0, 0, 0])
}

#[inline(always)]
pub fn syscall5(num: usize, a1: usize, a2: usize, a3: usize, a4: usize, a5: usize) -> isize {
    invoke(num, [a1, a2, a3, a4, a5, 0])
}

#[inline(always)]
pub fn syscall6(
    num: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
    a6: usize,
) -> isize {
    invoke(num, [a1, a2, a3, a4, a5, a6])
}
