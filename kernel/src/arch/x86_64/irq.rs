//! CPU-local maskable IRQ primitives. These do not mask NMI.
#[inline]
pub fn enabled()->bool{
    let flags:u64;
    unsafe{core::arch::asm!("pushfq; pop {}",out(reg)flags,options(nomem));}
    flags&(1<<9)!=0
}
/// # Safety
/// Caller runs with kernel privilege on the current CPU.
#[inline]
pub unsafe fn disable(){
    core::arch::asm!("cli",options(nostack));
}
/// # Safety
/// Kernel privilege, initialized IRQ entry and safe lock/context boundary.
#[inline]
pub unsafe fn enable(){
    core::arch::asm!("sti",options(nostack));
}
/// # Safety
/// Kernel privilege and a valid interrupt/park policy.
#[inline]
pub unsafe fn halt(){
    core::arch::asm!("hlt",options(nostack));
}
#[inline]
pub fn relax(){core::hint::spin_loop();}
/// # Safety
/// IRQs are masked on entry; caller finished the idle wake check without
/// yielding and has published its idle state. STI's interrupt shadow makes
/// the pending-IRQ check-to-HLT path safe against a lost wake.
#[inline]
pub unsafe fn idle_after_mask(were_enabled:bool){
    if were_enabled{
        core::arch::asm!("sti; hlt",options(nostack));
    }else{
        core::arch::asm!("sti; hlt; cli",options(nostack));
    }
}
/// Error path: no context switch or maskable IRQ is allowed to resume it.
pub unsafe fn park_forever()->!{
    disable();
    loop{halt();}
}
