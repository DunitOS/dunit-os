//! Boot-profile checks for the x86 SysV entry invariant, including interrupts
//! inside a normal backwards memmove. Never change the saved return flags.
use core::sync::atomic::{AtomicU64, Ordering};

const DF: u64 = 1 << 10;
static USER_DF_TIMERS: AtomicU64 = AtomicU64::new(0);

#[inline(always)]
pub(crate) fn check() {
    let flags: u64;
    unsafe {
        // Capture before CLD so the check cannot hide a broken entry stub.
        // Normalize before reporting failure: panic formatting also needs DF=0.
        core::arch::asm!("pushfq", "pop {}", "cld", out(reg) flags);
    }
    assert_eq!(flags & DF, 0, "[ENTRY-DF] FAIL inherited direction flag");
}

pub(crate) fn observe(frame: &crate::interrupts::InterruptFrame) {
    if frame.int_no == 32 && frame.cs & 3 == 3 && frame.rflags & DF != 0 {
        USER_DF_TIMERS.fetch_add(1, Ordering::Relaxed);
    }
}

pub(crate) fn user_df_timers() -> u64 {
    USER_DF_TIMERS.load(Ordering::Relaxed)
}

pub(crate) fn run() {
    let flags: u64;
    unsafe {
        // Synchronous real ISR entry also covers a kernel memmove window.
        // No ABI calls occur between STD and CLD in the interrupted context.
        core::arch::asm!("std", "int3", "pushfq", "pop {}", "cld", out(reg) flags);
    }
    assert_ne!(flags & DF, 0, "[ENTRY-DF] FAIL interrupt changed saved DF");
    crate::memory::serial_write("[ENTRY-DF] kernel interrupt restored DF OK\r\n");
}
