//! Feature-only AP probe dispatch and syscall interrupt-progress checks.
use core::sync::atomic::{AtomicU64, Ordering};
static GENERATION: AtomicU64 = AtomicU64::new(0);
static PHASE: AtomicU64 = AtomicU64::new(0);
static PROBE_LOCK: crate::sync::IrqSafeSpinLock<()> = crate::sync::IrqSafeSpinLock::new(());
static LOCK_PHASE: AtomicU64 = AtomicU64::new(0);
const HOLD_LOCK: u64 = 1;
const LOCK_HELD: u64 = 2;
const WAITING_FOR_LOCK: u64 = 3;
const PIT_PROGRESS: u64 = 4;
const RESULT: i64 = 0x1357_2468;

extern "C" {
    fn hal_mp_irq_probe() -> i32;
}

fn wait_for(mut predicate: impl FnMut() -> bool) -> bool {
    for _ in 0..100_000_000 {
        if predicate() {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

#[no_mangle]
pub extern "C" fn kernel_irq_progress_worker(cpu: u64) {
    if crate::process::remote_stop_smoke::run_on_ap(cpu) {
        return;
    }
    if cpu != 1 {
        return;
    }
    if LOCK_PHASE.load(Ordering::Acquire) == HOLD_LOCK {
        let _lock = PROBE_LOCK.lock();
        LOCK_PHASE.store(LOCK_HELD, Ordering::Release);
        if wait_for(|| LOCK_PHASE.load(Ordering::Acquire) == WAITING_FOR_LOCK) {
            let start = crate::clock::pit_interrupts();
            if wait_for(|| crate::clock::pit_interrupts().wrapping_sub(start) >= 3) {
                LOCK_PHASE.store(PIT_PROGRESS, Ordering::Release);
            }
        }
        return;
    }
    if PHASE.load(Ordering::Acquire) != 1 {
        return;
    }
    let generation = super::request(0).expect("BSP reschedule request admission");
    GENERATION.store(generation, Ordering::Release);
}

fn verify_contended_lock_progress() {
    LOCK_PHASE.store(HOLD_LOCK, Ordering::Release);
    assert_ne!(unsafe { hal_mp_irq_probe() }, 0, "contention probe requires AP");
    assert!(wait_for(|| LOCK_PHASE.load(Ordering::Acquire) == LOCK_HELD));
    LOCK_PHASE.store(WAITING_FOR_LOCK, Ordering::Release);
    {
        let _lock = PROBE_LOCK.lock();
        assert_eq!(LOCK_PHASE.load(Ordering::Acquire), PIT_PROGRESS);
        assert!(!crate::sync::interrupts_enabled());
    }
    assert!(crate::sync::interrupts_enabled());
    crate::serial_write("[IRQ-PROGRESS] PIT delivered while waiting for an AP-owned lock\r\n");
}

pub(crate) fn debug_log() -> i64 {
    assert_eq!(crate::cpu::index(), 0);
    assert!(crate::sync::interrupts_enabled(), "syscall body must permit IRQs");
    match PHASE.load(Ordering::Acquire) {
        0 => {
            let pid = crate::process::ProcessId(crate::process::current_tid().unwrap().0);
            assert!(matches!(crate::process::enter_user_process(pid), Err(crate::process::ProcessError::NotRunnable)));
            verify_contended_lock_progress();
            {
                let _lock = PROBE_LOCK.lock();
                assert!(!crate::sync::interrupts_enabled(), "task lock must mask IRQs");
                let start = crate::clock::pit_interrupts();
                PHASE.store(1, Ordering::Release);
                assert_ne!(unsafe { hal_mp_irq_probe() }, 0, "IRQ probe requires AP");
                let mut ready = false;
                for _ in 0..100_000_000 {
                    if GENERATION.load(Ordering::Acquire) != 0 { ready = true; break; }
                    core::hint::spin_loop();
                }
                assert!(ready, "AP ordinary IPI send timeout");
                assert_eq!(super::pending(), None, "masked IPI must remain pending in APIC");
                assert_eq!(crate::clock::pit_interrupts(), start, "PIT masked by lock");
            }
            assert!(crate::sync::interrupts_enabled());
            let start = crate::clock::pit_interrupts();
            let mut progressed = false;
            for _ in 0..200_000_000 {
                if super::pending().is_some() && crate::clock::pit_interrupts() - start >= 3 {
                    progressed = true; break;
                }
                core::hint::spin_loop();
            }
            assert!(progressed, "PIT/IPI progress inside syscall body");
            let generation = GENERATION.load(Ordering::Acquire);
            assert!(!super::acknowledged(0, generation), "delivery is not HAL return");
            PHASE.store(2, Ordering::Release);
            RESULT
        }
        2 => {
            let generation = GENERATION.load(Ordering::Acquire);
            assert!(super::acknowledged(0, generation), "ACK requires HAL/FPU/TLS return");
            assert!(PROBE_LOCK.try_lock().is_some(), "no mutex across HAL return");
            PHASE.store(3, Ordering::Release);
            crate::memory::serial_write("[IRQ-PROGRESS] PIT and AP IPI inside syscall; lock masks IRQ; HAL return ACK OK\r\n");
            crate::memory::serial_write("[IRQ-PROGRESS] nested dispatch refused while outer HAL owns the CPU\r\n");
            RESULT
        }
        _ => -22,
    }
}
