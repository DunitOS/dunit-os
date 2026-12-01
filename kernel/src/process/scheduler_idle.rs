//! Publish the idle CPU before its final work check. Enqueuers send the
//! ordinary reschedule vector after releasing the queue.
use crate::sync::InterruptGuard;
use core::sync::atomic::{AtomicU64, Ordering::SeqCst};

static IDLE_CPUS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn halt_if(no_work: impl FnOnce() -> bool) -> bool {
    let _irq = InterruptGuard::new();
    let cpu_bit = 1 << crate::cpu::index();
    IDLE_CPUS.fetch_or(cpu_bit, SeqCst);
    let halted = no_work();
    if halted {
        // STI's interrupt shadow covers HLT. A wake between the check and
        // sleep remains pending and immediately releases the halted CPU.
        unsafe { core::arch::asm!("sti; hlt; cli", options(nostack)); }
    }
    IDLE_CPUS.fetch_and(!cpu_bit, SeqCst);
    halted
}

pub(super) fn notify_ready() {
    let idle = IDLE_CPUS.load(SeqCst);
    if idle == 0 {
        return;
    }
    let mut targets = idle & !(1 << crate::cpu::index());
    while targets != 0 {
        let cpu = targets.trailing_zeros();
        targets &= targets - 1;
        // This interrupt only wakes the CPU. It creates no mailbox ticket
        // and does not acknowledge a stop or execution return.
        extern "C" { fn hal_mp_send_reschedule(cpu: u64) -> i32; }
        unsafe { hal_mp_send_reschedule(u64::from(cpu)); }
    }
}
