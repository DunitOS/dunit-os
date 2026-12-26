//! AP bring-up, bounded probes, IRQ transport and transfer to the common
//! scheduler. No allocator or recipient locks are held across rendezvous.
use crate::{
    arch::{
        apic, cpu_local,
        limine::{self, MpInfo},
        local_irq,
        mp_state::{prepare_ids, CpuSlot, Probe},
        registers::{cr3, SavedFlags},
    },
    cpu::CPU_CAPACITY,
};
use core::{
    ptr,
    sync::atomic::{AtomicBool, AtomicU64, Ordering::*},
};
const PROBE: u64 = 241;
const REPLY: u64 = 243;
const PMM_PROBE: u64 = 244;
const VM_PROBE: u64 = 245;
const RESCHEDULE: u64 = 246;
const IRQ_PROBE: u64 = 247;
const TIMER: u64 = apic::TIMER as u64;
const SPURIOUS: u64 = apic::SPURIOUS as u64;
const STACK_SIZE: u64 = 65536;
const SPIN_LIMIT: u64 = 500_000_000;

// Machine entry accesses these aligned words only after Limine's release
// publication. They remain immutable for the lifetime of the online APs.
#[no_mangle]
static hal_mp_cr3: AtomicU64 = AtomicU64::new(0);
#[no_mangle]
static hal_mp_stack_tops: [AtomicU64; CPU_CAPACITY] = [const { AtomicU64::new(0) }; CPU_CAPACITY];
#[no_mangle]
static hal_mp_count_state: AtomicU64 = AtomicU64::new(1);
static SLOTS: [CpuSlot; CPU_CAPACITY] = [const { CpuSlot::new() }; CPU_CAPACITY];
static PREPARED: AtomicBool = AtomicBool::new(false);
static DISPATCH: AtomicBool = AtomicBool::new(false);
static CLOCK_VERIFIED: AtomicU64 = AtomicU64::new(0);
static BSP_PIT_SEEN: AtomicBool = AtomicBool::new(false);
static BSP_WATCHDOG: AtomicBool = AtomicBool::new(false);
static PMM: Probe<CPU_CAPACITY> = Probe::new();
static VM: Probe<CPU_CAPACITY> = Probe::new();
extern "C" {
    fn hal_mp_ap_enter(info: *mut MpInfo) -> !;
    fn hal_load_idt();
    fn hal_init_gdt();
    fn syscall_init();
    fn hal_gdt_prepare(index: u64) -> i32;
    fn kernel_ap_dispatch() -> !;
}
#[cfg(feature = "boot-smoke-tests")]
extern "C" {
    fn kernel_pmm_probe_worker(index: u64);
    fn kernel_vm_probe_worker(index: u64);
    fn kernel_irq_progress_worker(index: u64);
}

type Worker = unsafe extern "C" fn(u64);
fn worker(vector: u64) -> Option<Worker> {
    #[cfg(feature = "boot-smoke-tests")]
    {
        match vector {
            PMM_PROBE => Some(kernel_pmm_probe_worker),
            VM_PROBE => Some(kernel_vm_probe_worker),
            IRQ_PROBE => Some(kernel_irq_progress_worker),
            _ => None,
        }
    }
    #[cfg(not(feature = "boot-smoke-tests"))]
    {
        let _ = vector;
        None
    }
}
fn count() -> usize {
    hal_mp_count_state.load(Relaxed) as usize
}
fn elapsed(start: u64, ticks: u64) -> bool {
    crate::cpu::kernel_mp_ticks().wrapping_sub(start) >= ticks
}
fn wait_until(ticks: u64, mut condition: impl FnMut() -> bool) -> bool {
    let start = crate::cpu::kernel_mp_ticks();
    for spins in 0..=SPIN_LIMIT {
        if condition() {
            return true;
        }
        if elapsed(start, ticks) || spins == SPIN_LIMIT {
            return false;
        }
        local_irq::relax();
    }
    false
}
fn wait_ticks(ticks: u64) -> bool {
    let start = crate::cpu::kernel_mp_ticks();
    for _ in 0..SPIN_LIMIT {
        if elapsed(start, ticks) {
            return true;
        }
        local_irq::relax();
    }
    false
}
unsafe fn send(cpu: usize, vector: u64) -> bool {
    apic::send(SLOTS[cpu].apic.load(Relaxed) as u32, vector as u32)
}
unsafe fn timer_init() -> bool {
    apic::store(0x3e0, 3);
    apic::store(0x320, 0x10000 | apic::TIMER);
    if !wait_ticks(1) {
        return false;
    }
    apic::store(0x380, u32::MAX);
    if !wait_ticks(5) {
        return false;
    }
    let period = (u32::MAX - apic::load(0x390)) / 5;
    if period == 0 {
        return false;
    }
    SLOTS[cpu_local::hal_cpu_index() as usize]
        .timer_period
        .store(u64::from(period), Relaxed);
    apic::store(0x320, 0x20000 | apic::TIMER);
    apic::store(0x380, period);
    true
}
unsafe fn reload_bsp_watchdog(periods: u32) {
    apic::store(
        0x380,
        (SLOTS[0].timer_period.load(Relaxed) as u32).wrapping_mul(periods),
    );
}
unsafe fn enable_bsp_watchdog() {
    let _flags = SavedFlags::mask();
    apic::store(0x320, apic::TIMER);
    BSP_WATCHDOG.store(true, Relaxed);
    reload_bsp_watchdog(if BSP_PIT_SEEN.load(Relaxed) { 5 } else { 2 });
}

#[no_mangle]
pub unsafe extern "C" fn hal_mp_apic_physical() -> u64 {
    if limine::mp_response().is_none() {
        0
    } else {
        apic::physical()
    }
}
#[no_mangle]
pub extern "C" fn hal_mp_uses_x2apic() -> i32 {
    i32::from(apic::is_x2())
}
#[no_mangle]
pub unsafe extern "C" fn hal_mp_prepare(mapped: u64) -> i32 {
    let Some(r) = limine::mp_response() else {
        return 1;
    };
    if r.cpu_count == 0 || r.cpu_count > CPU_CAPACITY as u64 || !apic::configure(mapped) {
        return 0;
    }
    SLOTS[0].apic.store(u64::from(r.bsp_lapic_id), Relaxed);
    hal_mp_count_state.store(r.cpu_count, Relaxed);
    for i in 1..count() {
        let stack = crate::cpu::kernel_cpu_alloc(STACK_SIZE, 16);
        if stack == 0
            || cpu_local::hal_cpu_local_prepare(i as u64) == 0
            || hal_gdt_prepare(i as u64) == 0
        {
            return 0;
        }
        let Some(top) = stack.checked_add(STACK_SIZE) else {
            return 0;
        };
        hal_mp_stack_tops[i].store(top, Relaxed);
    }
    apic::init(true);
    PREPARED.store(true, Release);
    1
}
#[no_mangle]
pub unsafe extern "C" fn hal_mp_pit_delivered() {
    if cpu_local::hal_cpu_index() != 0 {
        return;
    }
    BSP_PIT_SEEN.store(true, Relaxed);
    if BSP_WATCHDOG.load(Relaxed) {
        reload_bsp_watchdog(5);
    }
}
#[no_mangle]
pub unsafe extern "C" fn hal_mp_bsp_watchdog_expired() -> i32 {
    if !BSP_WATCHDOG.load(Relaxed) || apic::load(0x390) != 0 {
        return 0;
    }
    reload_bsp_watchdog(1);
    1
}

/// The machine entry switches stack and CR3 and enables FPU before calling
/// this compiler-generated Rust function. AP publication happens at start.
#[no_mangle]
pub unsafe extern "C" fn hal_mp_ap_main(info: *mut MpInfo) -> ! {
    let Some(info) = info.as_ref() else {
        local_irq::park_forever()
    };
    let i = info.extra.load(Acquire) as usize;
    if i == 0 || i >= count() {
        local_irq::park_forever();
    }
    cpu_local::hal_cpu_local_init(i as u64);
    hal_init_gdt();
    hal_load_idt();
    syscall_init();
    apic::init(false);
    crate::memory::tlb::kernel_cpu_track_root(i as u64, cr3());
    local_irq::enable();
    if !timer_init() {
        local_irq::park_forever();
    }
    let work = (0..65536u64).fold(0u64, |sum, n| sum + n * (i as u64 + 1));
    SLOTS[i].work.store(work, Relaxed);
    SLOTS[i].ready.store(1, Release);
    loop {
        local_irq::disable();
        if DISPATCH.load(Acquire) {
            break;
        }
        local_irq::idle_after_mask(true);
    }
    local_irq::enable();
    kernel_ap_dispatch()
}
#[no_mangle]
pub unsafe extern "C" fn hal_mp_interrupt(vector: u64) -> i32 {
    if !PREPARED.load(Acquire)
        || !matches!(
            vector,
            PROBE | TIMER | REPLY | PMM_PROBE | VM_PROBE | RESCHEDULE | IRQ_PROBE | SPURIOUS
        )
    {
        return 0;
    }
    let i = cpu_local::hal_cpu_index() as usize;
    if i >= count() {
        return 0;
    }
    let slot = &SLOTS[i];
    match vector {
        RESCHEDULE | IRQ_PROBE => {
            // EOI before an isolated worker sends ordinary reschedule IPI.
            apic::store(0xb0, 0);
            if vector == RESCHEDULE {
                crate::cpu::reschedule::kernel_reschedule_ipi();
            } else if i != 0 {
                if let Some(worker) = worker(vector) {
                    worker(i as u64);
                }
            }
            return 1;
        }
        PMM_PROBE | VM_PROBE => {
            let probe = if vector == VM_PROBE { &VM } else { &PMM };
            if let Some(worker) = worker(vector) {
                if probe.enter(i) {
                    let mut gate = probe.gate();
                    while gate == 0 {
                        local_irq::relax();
                        gate = probe.gate();
                    }
                    if gate == 1 {
                        worker(i as u64);
                    }
                    probe.finish(i);
                }
            }
        }
        TIMER => {
            let ticks = slot.ticks.fetch_add(1, Relaxed).wrapping_add(1);
            if i != 0 && ticks >= 2 && slot.request.load(Acquire) != 0 && !DISPATCH.load(Acquire) {
                apic::store(0x320, 0x10000 | apic::TIMER);
            }
        }
        PROBE => {
            let request = slot.request.load(Acquire);
            slot.clock.store(crate::clock::kernel_clock_ns(), Relaxed);
            slot.ack.store(request, Release);
            if slot.ticks.load(Relaxed) >= 2 {
                apic::store(0x320, 0x10000 | apic::TIMER);
            }
            let _ = send(0, REPLY);
        }
        REPLY => {
            SLOTS[0].ack.fetch_add(1, Release);
        }
        _ => {}
    }
    if vector != SPURIOUS {
        apic::store(0xb0, 0);
    }
    1
}
#[no_mangle]
pub unsafe extern "C" fn hal_mp_start() -> i32 {
    let Some(r) = limine::mp_response() else {
        SLOTS[0].ready.store(1, Release);
        CLOCK_VERIFIED.store(1, Relaxed);
        return 1;
    };
    let n = count();
    if !PREPARED.load(Acquire) || r.cpu_count != n as u64 || n > CPU_CAPACITY || r.cpus.is_null() {
        return 0;
    }
    let mut ids = [0u32; CPU_CAPACITY];
    let mut cpus = [ptr::null_mut::<MpInfo>(); CPU_CAPACITY];
    for i in 0..n {
        let cpu = r.cpus.add(i).read();
        let Some(info) = cpu.as_ref() else {
            return 0;
        };
        ids[i] = info.lapic_id;
        cpus[i] = cpu;
    }
    if !prepare_ids(&ids[..n], r.bsp_lapic_id, apic::is_x2()) {
        return 0;
    }
    hal_mp_cr3.store(cr3(), Relaxed);
    let mut slot = 1;
    for &cpu in &cpus[..n] {
        let info = &*cpu;
        if info.lapic_id == r.bsp_lapic_id {
            continue;
        }
        SLOTS[slot].apic.store(u64::from(info.lapic_id), Relaxed);
        info.extra.store(slot as u64, Relaxed);
        info.goto_address.store(hal_mp_ap_enter as *mut (), Release);
        slot += 1;
    }
    if slot != n || !timer_init() {
        return 0;
    }
    SLOTS[0].ready.store(1, Release);
    if !wait_until(1000, || (1..n).all(|i| SLOTS[i].ready.load(Acquire) != 0)) {
        return 0;
    }
    // Equal APIC pending vectors can coalesce. One round trip at a time.
    CLOCK_VERIFIED.store(1, Relaxed);
    for i in 1..n {
        let before = crate::clock::kernel_clock_ns();
        SLOTS[i].request.store(1, Release);
        if !send(i, PROBE) {
            return 0;
        }
        if !wait_until(1000, || {
            SLOTS[i].ack.load(Acquire) == 1 && SLOTS[0].ack.load(Acquire) == i as u64
        }) {
            return 0;
        }
        let remote = SLOTS[i].clock.load(Relaxed);
        if remote < before || remote > crate::clock::kernel_clock_ns() {
            return 0;
        }
        CLOCK_VERIFIED.fetch_add(1, Relaxed);
    }
    if !wait_until(1000, || (0..n).all(|i| SLOTS[i].ticks.load(Relaxed) >= 2)) {
        return 0;
    }
    enable_bsp_watchdog();
    1
}
#[no_mangle]
pub extern "C" fn hal_mp_count() -> u64 {
    count() as u64
}
#[no_mangle]
pub unsafe extern "C" fn hal_mp_enable_dispatch() -> i32 {
    DISPATCH.store(true, Release);
    for i in 1..count() {
        if hal_mp_send_reschedule(i as u64) == 0 {
            return 0;
        }
    }
    1
}
#[no_mangle]
pub unsafe extern "C" fn hal_mp_dispatch_timer(enabled: i32) {
    let cpu = cpu_local::hal_cpu_index() as usize;
    apic::store(
        0x320,
        (if enabled != 0 { 0x20000 } else { 0x10000 }) | apic::TIMER,
    );
    apic::store(
        0x380,
        if enabled != 0 {
            SLOTS[cpu].timer_period.load(Relaxed) as u32
        } else {
            0
        },
    );
}
#[no_mangle]
pub unsafe extern "C" fn hal_mp_snapshot(i: u64, out: *mut u64) {
    if i >= count() as u64 || out.is_null() {
        return;
    }
    let s = &SLOTS[i as usize];
    for (j, v) in [
        s.apic.load(Relaxed),
        s.ready.load(Acquire),
        s.ack.load(Acquire),
        s.ticks.load(Relaxed),
        s.work.load(Relaxed),
    ]
    .into_iter()
    .enumerate()
    {
        out.add(j).write(v);
    }
}

unsafe fn run_boot_probe(probe: &Probe<CPU_CAPACITY>, vector: u64) -> bool {
    let Some(worker) = worker(vector) else {
        return false;
    };
    if cpu_local::hal_cpu_index() != 0 || !local_irq::enabled() || !probe.request() {
        return false;
    }
    let n = count();
    for i in 1..n {
        if !send(i, vector) {
            probe.abort();
            return false;
        }
    }
    if !wait_until(1000, || probe.ready(n)) {
        probe.abort();
        return false;
    }
    probe.launch();
    worker(0);
    wait_until(1000, || probe.done(n))
}
#[no_mangle]
pub unsafe extern "C" fn hal_mp_run_pmm_probe() -> i32 {
    i32::from(run_boot_probe(&PMM, PMM_PROBE))
}
#[no_mangle]
pub unsafe extern "C" fn hal_mp_run_vm_probe() -> i32 {
    i32::from(run_boot_probe(&VM, VM_PROBE))
}
#[no_mangle]
pub extern "C" fn hal_mp_clock_verified() -> u64 {
    CLOCK_VERIFIED.load(Relaxed)
}
fn target_ready(cpu: u64) -> bool {
    PREPARED.load(Acquire) && cpu < count() as u64 && SLOTS[cpu as usize].ready.load(Acquire) != 0
}
#[no_mangle]
pub unsafe extern "C" fn hal_mp_send_nmi(cpu: u64) -> i32 {
    i32::from(target_ready(cpu) && send(cpu as usize, 4 << 8))
}
#[no_mangle]
pub unsafe extern "C" fn hal_mp_send_reschedule(cpu: u64) -> i32 {
    i32::from(target_ready(cpu) && send(cpu as usize, RESCHEDULE))
}
#[no_mangle]
pub unsafe extern "C" fn hal_mp_irq_probe_cpu(cpu: u64) -> i32 {
    if worker(IRQ_PROBE).is_none()
        || cpu == 0
        || cpu >= count() as u64
        || cpu_local::hal_cpu_index() != 0
        || DISPATCH.load(Acquire)
        || SLOTS[cpu as usize].ready.load(Acquire) == 0
    {
        return 0;
    }
    i32::from(send(cpu as usize, IRQ_PROBE))
}
#[no_mangle]
pub unsafe extern "C" fn hal_mp_irq_probe() -> i32 {
    hal_mp_irq_probe_cpu(1)
}
