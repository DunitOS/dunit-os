pub use crate::interrupts::InterruptFrame;

/// Read an aligned, mapped device register. The caller owns its mapping lifetime.
#[inline]
pub unsafe fn mmio_read32(register: *const u32) -> u32 {
    core::ptr::read_volatile(register)
}

/// Write an aligned, mapped device register. Device ordering belongs to the driver.
#[inline]
pub unsafe fn mmio_write32(register: *mut u32, value: u32) {
    core::ptr::write_volatile(register, value);
}

extern "C" {
    fn hal_installed_root_mode() -> i32;
    pub fn hal_init();
    pub fn hal_boot_epoch_seconds() -> i64;
    pub fn hal_init_gdt();
    pub fn hal_init_idt();
    pub fn syscall_init();
    pub fn hal_enable_interrupts();
    pub fn hal_disable_interrupts();
    pub fn hal_outb(port: u16, value: u8);
    pub fn hal_inb(port: u16) -> u8;
    pub fn hal_outw(port: u16, value: u16);
    pub fn hal_inw(port: u16) -> u16;
    pub fn hal_outl(port: u16, value: u32);
    pub fn hal_inl(port: u16) -> u32;
    pub fn syscall_set_kernel_stack_top(stack_top: u64);
    pub fn syscall_reset_kernel_stack();
    pub fn syscall_get_escape_kernel_rsp() -> u64;
    pub fn syscall_get_escape_active() -> u64;
    pub fn syscall_get_user_rsp() -> u64;
    pub fn syscall_restore_escape_state(kernel_rsp: u64, active: u64);
    pub fn syscall_capture_user_context(context: *mut crate::process::CpuContext, return_rax: u64);
    pub fn syscall_restart_user_context(context: *mut crate::process::CpuContext);
    #[cfg(feature = "boot-smoke-tests")]
    pub fn run_user_syscall_smoke(entry: u64, stack_top: u64);
    pub fn run_user_process(entry: u64, stack_top: u64, argc: u64, argv: u64, envp: u64);
    pub fn run_user_context(context: *const crate::process::CpuContext);
    pub fn set_user_fpu_state(state: *mut u8);
    pub fn set_fs_base(base: u64);
    pub fn get_fs_base() -> u64;
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstalledRootMode {
    Default,
    Installed,
    Recovery,
    SessionV1,
    DwmV1,
    LiveVolatile,
    LiveTerminal,
}

impl InstalledRootMode {
    pub(crate) fn uses_live_seat(self)->bool{matches!(self,Self::Default|Self::LiveVolatile)}
    pub(crate) fn uses_pinned_system(self) -> bool {
        matches!(self, Self::SessionV1 | Self::DwmV1)
    }
}

pub(crate) fn installed_root_mode() -> InstalledRootMode {
    match unsafe { hal_installed_root_mode() } {
        1 => InstalledRootMode::Installed,
        2 => InstalledRootMode::Recovery,
        3 => InstalledRootMode::SessionV1,
        4 => InstalledRootMode::DwmV1,
        5 => InstalledRootMode::LiveVolatile,
        6 => InstalledRootMode::LiveTerminal,
        _ => InstalledRootMode::Default,
    }
}

#[no_mangle]
pub extern "C" fn interrupt_handler(frame: *const InterruptFrame) -> u64 {
    #[cfg(feature = "boot-smoke-tests")]
    assert_kernel_direction_flag();
    let frame = unsafe { &*frame };
    #[cfg(feature = "boot-smoke-tests")]
    if frame.cs & 3 == 3 && frame.rflags & 0x400 != 0 {
        USER_DF_IRQ.store(true, core::sync::atomic::Ordering::Relaxed);
    }

    // NMI must always unwind its own IST frame, including unsolicited NMIs.
    if frame.int_no == 2 {
        crate::memory::tlb::handle_nmi();
        return 0;
    }

    use crate::interrupts::*;

    if frame.int_no>=240 {
        extern "C"{fn hal_mp_interrupt(vector:u64)->i32;}
        if unsafe{hal_mp_interrupt(frame.int_no)}!=0 {
            let lapic_timer = frame.int_no == 242;
            let ap_timer = lapic_timer && crate::cpu::index() != 0;
            let fallback_tick = lapic_timer && !ap_timer && handle_bsp_lapic_timer();
            if frame.cs & 3 == 3 && (lapic_timer || frame.int_no == 246) {
                crate::sync::enable_interrupts();
                if fallback_tick {
                    service_deferred();
                } else if ap_timer && crate::clock::is_high_resolution() {
                    // Active APs already interrupt for preemption. Check
                    // absolute wait deadlines at this interruptible boundary.
                    crate::process::wake_expired_waiters();
                }
                if lapic_timer && unsafe { syscall_get_escape_active() } != 0 {
                    crate::process::timer_preempt_save_and_schedule(frame);
                }
                return finish_user_interrupt(frame);
            }
            return 0;
        }
    }
    // Page fault handling first saves CR2. Other recoverable CPL3 exceptions
    // already have their full context saved and may enter task/VM code with IF.
    if frame.cs & 3 == 3 && frame.int_no < 32 && !matches!(frame.int_no, 8 | 14 | 18) {
        crate::sync::enable_interrupts();
    }
    #[cfg(feature = "boot-smoke-tests")]
    let hard_irq = (32..=47).contains(&frame.int_no);
    #[cfg(feature = "boot-smoke-tests")]
    if hard_irq {
        crate::cpu::runtime().hard_irq.store(true, core::sync::atomic::Ordering::Relaxed);
    }
    match frame.int_no {
        0 => handle_divide_by_zero(frame),
        1 => handle_debug(frame),
        2 => handle_unknown_interrupt(frame),
        3 => handle_breakpoint(frame),
        4 => handle_overflow(frame),
        5 => handle_bound_range(frame),
        6 => handle_invalid_opcode(frame),
        7 => handle_device_not_available(frame),
        8 => handle_double_fault(frame),
        10 => handle_invalid_tss(frame),
        11 => handle_segment_not_present(frame),
        12 => handle_stack_segment_fault(frame),
        13 => handle_general_protection_fault(frame),
        14 => handle_page_fault(frame),
        16 => handle_x87_floating_point(frame),
        17 => handle_alignment_check(frame),
        18 => handle_machine_check(frame),
        19 => handle_simd_floating_point(frame),
        20 => handle_virtualization(frame),
        30 => handle_security_exception(frame),
        32 => handle_timer(),
        33 => handle_keyboard(frame),
        44 => handle_mouse(frame),
        irq @ 32..=47 if crate::drivers::net::handle_irq((irq - 32) as u8) => {
            // Device causes were latched before the PIC acknowledgement.
            // Continue through the common CPL3 return boundary below.
            handle_unknown_interrupt(frame);
        }
        _ => handle_unknown_interrupt(frame),
    }
    #[cfg(feature = "boot-smoke-tests")]
    if hard_irq {
        crate::cpu::runtime().hard_irq.store(false, core::sync::atomic::Ordering::Relaxed);
    }

    // A pending user fault remains set until the process runner consumes it.
    // An IRQ may arrive after the escape trampoline's STI/RET, while execution
    // is already back in the kernel and the escape frame is inactive. Never
    // consume that user's request from a nested kernel interrupt: escaping a
    // second time would enter the trampoline's inactive-frame halt path.
    if frame.cs & 3 != 3 {
        return 0;
    }
    crate::sync::enable_interrupts();
    if (32..=47).contains(&frame.int_no) {
        // The ISR has saved the incoming frame and acknowledged the source.
        // Nested CPL0 IRQs only publish device work and return to this frame.
        service_deferred();
        if frame.int_no == 32 && unsafe { syscall_get_escape_active() } != 0 {
            crate::process::timer_preempt_save_and_schedule(frame);
        }
    }
    finish_user_interrupt(frame)
}

fn finish_user_interrupt(frame: &InterruptFrame) -> u64 {
    loop {
        let observed = crate::cpu::reschedule::pending();
        let action = if crate::process::preempt_switch_requested() {
            crate::process::clear_preempt_switch();
            2
        } else if crate::process::user_fault_escape_requested() {
            1
        } else if observed.is_some_and(|generation| {
            crate::process::reschedule_user_interrupt(frame, generation)
        }) {
            2
        } else {
            0
        };
        crate::sync::disable_interrupts();
        let pending = crate::cpu::reschedule::pending();
        if action != 0 {
            // A fault or timer handback satisfies a concurrent stop delivery
            // for this lease. Publish the ACK only after the actual HAL return.
            if let Some(generation) = pending {
                crate::cpu::reschedule::capture(generation);
            }
            return action;
        }
        if pending == observed {
            return 0;
        }
        // A nested CPL0 IPI delivered work after the snapshot. Check it before
        // IRET, without holding task locks across the final masked boundary.
        crate::sync::enable_interrupts();
    }
}

// The userspace preemption smoke deliberately holds DF across timer ticks.
#[cfg(feature = "boot-smoke-tests")]
static USER_DF_IRQ: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
#[cfg(feature = "boot-smoke-tests")]
pub(crate) fn user_df_irq_observed() -> bool {
    USER_DF_IRQ.load(core::sync::atomic::Ordering::Relaxed)
}
#[cfg(feature = "boot-smoke-tests")]
pub(crate) fn assert_kernel_direction_flag() {
    let flags: u64;
    unsafe {
        core::arch::asm!("pushfq", "pop {}", out(reg) flags);
    }
    assert_eq!(flags & 0x400, 0, "kernel ABI entered with DF set");
}
