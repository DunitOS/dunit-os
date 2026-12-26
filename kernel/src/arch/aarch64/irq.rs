//! AArch64 CPU-local IRQ mask primitives. These change only PSTATE.I, not
//! debug, SError or FIQ masks. They require a privileged exception level.
#[inline]
pub fn enabled()->bool{
    let daif:u64;
    unsafe{core::arch::asm!("mrs {}, daif",out(reg)daif,options(nomem,nostack,preserves_flags));}
    daif&(1<<7)==0
}
/// # Safety
/// Caller owns the current CPU's privileged IRQ state.
#[inline]
pub unsafe fn disable(){
    core::arch::asm!("msr daifset, #2","isb",options(nostack,preserves_flags));
}
/// # Safety
/// The vector table/controller and safe IRQ delivery boundary must exist.
#[inline]
pub unsafe fn enable(){
    core::arch::asm!("msr daifclr, #2","isb",options(nostack,preserves_flags));
}
/// # Safety
/// Caller has selected the appropriate privileged idle/park policy.
#[inline]
pub unsafe fn halt(){
    core::arch::asm!("dsb sy","wfi",options(nostack,preserves_flags));
}
#[inline]
pub fn relax(){core::hint::spin_loop();}
/// Terminal error path, not an interruptible scheduler idle operation.
pub unsafe fn park_forever()->!{
    disable();
    loop{halt();}
}
// Scheduler idle_after_mask is deliberately not supplied here. Unlike x86
// STI;HLT, ARM WFI/IRQ wake requires a proved GIC+exception delivery protocol.
// The AArch64 bootstrap exercises the real mask primitives independently;
// scheduler admission still requires a native no-lost-wake test.
