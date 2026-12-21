/// Enable x87/SSE for Rust code compiled with SSE instructions.
pub unsafe fn init_fpu() {
    let mut cr0: u64;
    core::arch::asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack));
    cr0 &= !(1 << 3); // TS: no longer "task switched"
    cr0 &= !(1 << 2); // EM: no x87 emulation
    cr0 |= 1 << 1; // MP: monitor coprocessor
    core::arch::asm!("mov cr0, {}", in(reg) cr0, options(nomem, nostack));

    let mut cr4: u64;
    core::arch::asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack));
    cr4 &= !(1 << 16); // No user WRGSBASE: GS anchors kernel CPU-local state.
    cr4 |= 1 << 9; // OSFXSR: enable FXSAVE/FXRSTOR and SSE
    cr4 |= 1 << 10; // OSXMMEXCPT: enable SIMD FP exceptions
    core::arch::asm!("mov cr4, {}", in(reg) cr4, options(nomem, nostack));

    core::arch::asm!("fninit", options(nostack, preserves_flags));
}

include!("cpu_layout.rs");
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
#[repr(align(64))]
pub struct Runtime {
    pub current_pid: AtomicU64,
    pub active_space:core::sync::atomic::AtomicUsize,
    pub exit_requested: AtomicBool,
    pub yield_requested: AtomicBool,
    pub(crate) exec_handoff: AtomicBool,
    pub(crate) wait_resume: AtomicU64,
    pub schedule_hint: AtomicU64,
    pub exit_code: AtomicI32,
    pub exit_kind: AtomicI32,
    pub preempt_switch_requested: AtomicBool,
    #[cfg(feature = "boot-smoke-tests")]
    pub hard_irq: AtomicBool,
}
impl Runtime {
    const fn new() -> Self {
        Self {
            current_pid: AtomicU64::new(0),
            active_space:core::sync::atomic::AtomicUsize::new(0),
            exit_requested: AtomicBool::new(false),
            yield_requested: AtomicBool::new(false),
            exec_handoff: AtomicBool::new(false),
            wait_resume: AtomicU64::new(0),
            schedule_hint: AtomicU64::new(0),
            exit_code: AtomicI32::new(0),
            exit_kind: AtomicI32::new(0),
            preempt_switch_requested: AtomicBool::new(false),
            #[cfg(feature = "boot-smoke-tests")]
            hard_irq: AtomicBool::new(false),
        }
    }
}
static RUNTIME: [Runtime; CPU_CAPACITY] = [const { Runtime::new() }; CPU_CAPACITY];
static DISPATCH_CPUS: AtomicU64 = AtomicU64::new(1);
pub fn index() -> usize {
    unsafe {
        extern "C" {
            fn hal_cpu_index() -> u64;
        }
        hal_cpu_index() as usize
    }
}
pub fn runtime() -> &'static Runtime {
    &RUNTIME[index()]
}

extern "C" {
    fn hal_mp_apic_physical() -> u64;
    fn hal_mp_uses_x2apic() -> i32;
    fn hal_mp_prepare(mapped: u64) -> i32;
    fn hal_mp_start() -> i32;
    fn hal_mp_count() -> u64;
    fn hal_mp_clock_verified() -> u64;
    fn hal_mp_snapshot(index: u64, out: *mut u64);
    fn hal_mp_enable_dispatch() -> i32;
    fn hal_smp_dispatch_disabled() -> i32;
}
#[no_mangle]
pub extern "C" fn kernel_mp_ticks() -> u64 {
    crate::clock::monotonic_ticks()
}

#[cfg(feature = "boot-smoke-tests")]
pub(crate) fn timer_irq_count(counter: u64) -> Option<u64> {
    let Some(cpu) = counter.checked_sub(1) else {
        return Some(crate::clock::pit_interrupts());
    };
    if cpu >= unsafe { hal_mp_count() } {
        return None;
    }
    let mut state = [0u64; 5];
    unsafe { hal_mp_snapshot(cpu, state.as_mut_ptr()) };
    Some(state[3])
}

pub fn prepare_multiprocessor() {
    let phys = unsafe { hal_mp_apic_physical() };
    let mapped = if phys != 0 {
        crate::memory::vmm::map_mmio_region(phys as usize, 4096).expect("local APIC mapping") as u64
    } else {
        0
    };
    assert_ne!(unsafe { hal_mp_prepare(mapped) }, 0, "CPU-local/APIC setup");
    let mode = if unsafe { hal_mp_uses_x2apic() } != 0 {
        "[SMP] apic_mode=x2apic-msr\r\n"
    } else if mapped != 0 {
        "[SMP] apic_mode=xapic-mmio\r\n"
    } else {
        "[SMP] apic_mode=not-configured\r\n"
    };
    crate::memory::serial_write(mode);
}
pub fn start_multiprocessor() {
    let result = unsafe { hal_mp_start() };
    let count = unsafe { hal_mp_count() };
    for i in 0..count {
        let mut state = [0u64; 5];
        unsafe { hal_mp_snapshot(i, state.as_mut_ptr()) };
        let mut line = crate::FmtBuf::new();
        line.push_str("[SMP] cpu=");
        line.push_u64(i);
        line.push_str(" apic=");
        line.push_u64(state[0]);
        line.push_str(" ready=");
        line.push_u64(state[1]);
        line.push_str(" ipi=");
        line.push_u64(state[2]);
        line.push_str(" timer=");
        line.push_u64(state[3]);
        line.push_str(" work=");
        line.push_u64(state[4]);
        line.push_str("\r\n");
        crate::memory::serial_write(line.as_str());
    }
    assert_ne!(result, 0, "AP startup/timer/IPI/clock handshake");
    assert_eq!(unsafe {hal_mp_clock_verified()},count,"cross-CPU clock brackets");
    crate::memory::tlb::online(count as usize);
    let mut clock_line=crate::FmtBuf::new();
    clock_line.push_str("[CLOCK-SMP] bracketed_cpus=");clock_line.push_u64(count);clock_line.push_str("\r\n");
    crate::memory::serial_write(clock_line.as_str());
    let mut line = crate::FmtBuf::new();
    line.push_str("[SMP] hardware_online=");
    line.push_u64(count);
    line.push_str(" scheduler=up dispatch_cpus=1 APs=parked\r\n");
    crate::memory::serial_write(line.as_str());
}

/// Release APs after all boot-only workspace and execution probes are done.
pub fn enable_application_dispatch() {
    let count = unsafe { hal_mp_count() };
    if count < 2 || unsafe { hal_smp_dispatch_disabled() } != 0 {
        return;
    }
    assert_ne!(unsafe { hal_mp_enable_dispatch() }, 0, "AP dispatch IPI delivery");
    let deadline = crate::clock::monotonic_ns().saturating_add(2_000_000_000);
    while u64::from(DISPATCH_CPUS.load(Ordering::Acquire).count_ones()) != count {
        assert!(crate::clock::monotonic_ns() < deadline, "AP dispatch entry");
        core::hint::spin_loop();
    }
    let mut line = crate::FmtBuf::new();
    line.push_str("[SMP-DISPATCH] dispatch_cpus=");
    line.push_u64(count);
    line.push_str("\r\n");
    crate::serial_write(line.as_str());
}

pub(crate) fn record_dispatch_online() {
    DISPATCH_CPUS.fetch_or(1 << index(), Ordering::Release);
}

/// Permanent per-online-CPU storage allocated on the BSP before AP publication.
/// AP paths never allocate, and parked CPU stacks cannot be reclaimed.
#[no_mangle]
pub extern "C" fn kernel_cpu_alloc(size: u64, alignment: u64) -> u64 {
    if size == 0 {
        return 0;
    }
    let Ok(layout) = core::alloc::Layout::from_size_align(size as usize, alignment as usize) else {
        return 0;
    };
    unsafe { alloc::alloc::alloc_zeroed(layout) as u64 }
}

#[path = "reschedule.rs"]
pub mod reschedule;
