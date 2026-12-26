//! ARM architected virtual counter and timer registers. GIC routing,
//! nanosecond conversion and deadline ownership live in their own layers.
use core::arch::asm;

pub(crate) fn counter() -> u64 {
    let value: u64;
    unsafe {
        asm!("isb","mrs {}, CNTVCT_EL0",out(reg)value,options(nomem,nostack));
    }
    value
}
pub(crate) fn frequency() -> u64 {
    let value: u64;
    unsafe {
        asm!("mrs {}, CNTFRQ_EL0",out(reg)value,options(nomem,nostack));
    }
    value
}
pub(crate) unsafe fn disable() {
    asm!("msr CNTV_CTL_EL0, xzr", "isb", options(nostack));
}
pub(crate) unsafe fn program_compare(when: u64) {
    asm!("msr CNTV_CVAL_EL0, {when}","msr CNTV_CTL_EL0, {on}","isb",
        when=in(reg)when,on=in(reg)1u64,options(nostack));
}
pub(crate) fn expired() -> bool {
    let status: u64;
    unsafe {
        asm!("mrs {}, CNTV_CTL_EL0",out(reg)status,options(nomem,nostack));
    }
    status & 5 == 5 // ENABLE and ISTATUS
}
pub(crate) fn compare() -> u64 {
    let value: u64;
    unsafe {
        asm!("mrs {}, CNTV_CVAL_EL0",out(reg)value,options(nomem,nostack));
    }
    value
}
