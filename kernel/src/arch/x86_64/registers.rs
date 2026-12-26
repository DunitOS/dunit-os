//! x86 privileged scalar register operations shared by CPU-local and APIC HAL.
use core::arch::asm;
#[inline]
pub(super) unsafe fn rdmsr(register: u32) -> u64 {
    let (a, d): (u32, u32);
    asm!("rdmsr",in("ecx")register,out("eax")a,out("edx")d,options(nostack,preserves_flags));
    (u64::from(d) << 32) | u64::from(a)
}
#[inline]
pub(super) unsafe fn wrmsr(register: u32, value: u64) {
    asm!("wrmsr",in("ecx")register,in("eax")value as u32,in("edx")(value>>32)as u32,options(nostack,preserves_flags));
}
#[inline]
pub(super) unsafe fn cr3() -> u64 {
    let value;
    asm!("mov {}, cr3",out(reg)value,options(nostack,preserves_flags));
    value
}
/// Exact flags save/restore across the local APIC ICR critical section. Its
/// owning CPU may be in an IRQ handler. No shared lock is acquired.
pub(super) struct SavedFlags(u64);
impl SavedFlags {
    pub unsafe fn mask() -> Self {
        let flags;
        asm!("pushfq; pop {}; cli",out(reg)flags);
        Self(flags)
    }
}
impl Drop for SavedFlags {
    fn drop(&mut self) {
        unsafe {
            asm!("push {}; popfq",in(reg)self.0);
        }
    }
}
