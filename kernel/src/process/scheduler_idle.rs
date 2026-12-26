//! Publish the idle CPU before its final work check. Enqueuers send the
//! ordinary reschedule vector after releasing the queue.
use crate::sync::{disable_interrupts, enable_interrupts, interrupts_enabled};
use core::sync::atomic::{AtomicU64, Ordering::SeqCst};

static IDLE_CPUS: AtomicU64 = AtomicU64::new(0);
static POKED_CPUS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn halt_if(no_work: impl FnOnce() -> bool) -> bool {
    let cpu_bit = 1 << crate::cpu::index();
    POKED_CPUS.fetch_and(!cpu_bit, SeqCst);
    IDLE_CPUS.fetch_or(cpu_bit, SeqCst);
    let mut halted = false;
    if no_work() {
        let were_enabled = interrupts_enabled();
        disable_interrupts();
        if POKED_CPUS.load(SeqCst) & cpu_bit == 0 && !crate::interrupts::has_deferred_work() {
            // The architecture performs the no-lost-wake transition
            // after this final check with local IRQs masked.
            unsafe { crate::arch::local_irq::idle_after_mask(were_enabled); }
            halted = true;
        } else if were_enabled {
            enable_interrupts();
        }
    }
    IDLE_CPUS.fetch_and(!cpu_bit, SeqCst);
    halted
}

pub(crate) fn record_wake() {
    POKED_CPUS.fetch_or(1 << crate::cpu::index(), SeqCst);
}

pub(crate) fn notify_ready() {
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
