//! Feature-only HAL timing for a real framebuffer syscall.
use core::sync::atomic::{AtomicBool, Ordering};

#[no_mangle]
pub static syscall_irq_probe_number: u64 = super::Syscall::FbPresent as u64;

pub(super) fn report_completed() {
    static REPORTED: AtomicBool = AtomicBool::new(false);
    if REPORTED.load(Ordering::Relaxed) {
        return;
    }
    extern "C" {
        fn hal_take_syscall_irq_sample(out: *mut u64);
    }
    let mut ticks = [0; 2];
    unsafe { hal_take_syscall_irq_sample(ticks.as_mut_ptr()) };
    if ticks.contains(&0) || REPORTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let mut line = crate::FmtBuf::new();
    line.push_str("[SYSCALL-IRQ] fb_present entry_ns=");
    line.push_u64(crate::clock::probe_ticks_to_ns(ticks[0]).unwrap());
    line.push_str(" final_return_ns=");
    line.push_u64(crate::clock::probe_ticks_to_ns(ticks[1]).unwrap());
    line.push_str("\r\n");
    crate::serial_write(line.as_str());
}
