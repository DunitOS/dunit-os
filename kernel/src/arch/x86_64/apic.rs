//! xAPIC MMIO / x2APIC MSR transport. Mode and MMIO mapping are published by
//! BSP before any AP launch or local APIC interrupt handling.
use crate::arch::{
    local_irq,
    registers::{rdmsr, wrmsr, SavedFlags},
};
use core::{
    arch::asm,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
static X2: AtomicBool = AtomicBool::new(false);
static MMIO: AtomicU64 = AtomicU64::new(0);
pub(super) const TIMER: u32 = 242;
pub(super) const SPURIOUS: u32 = 255;

pub(super) unsafe fn physical() -> u64 {
    let base = rdmsr(0x1b);
    X2.store(base & (1 << 10) != 0, Ordering::Relaxed);
    if is_x2() {
        0
    } else {
        base & 0xffffff000
    }
}
pub(super) fn is_x2() -> bool {
    X2.load(Ordering::Relaxed)
}
pub(super) unsafe fn configure(mapped: u64) -> bool {
    X2.store(rdmsr(0x1b) & (1 << 10) != 0, Ordering::Relaxed);
    MMIO.store(mapped, Ordering::Relaxed);
    is_x2() || mapped != 0
}
#[inline]
pub(super) unsafe fn load(offset: u32) -> u32 {
    if is_x2() {
        rdmsr(0x800 + offset / 16) as u32
    } else {
        ((MMIO.load(Ordering::Relaxed) + u64::from(offset)) as *const u32).read_volatile()
    }
}
#[inline]
pub(super) unsafe fn store(offset: u32, value: u32) {
    if is_x2() {
        wrmsr(0x800 + offset / 16, u64::from(value));
    } else {
        ((MMIO.load(Ordering::Relaxed) + u64::from(offset)) as *mut u32).write_volatile(value);
    }
}
pub(super) unsafe fn init(bsp: bool) {
    wrmsr(0x1b, rdmsr(0x1b) | (1 << 11));
    for (offset, value) in [
        (0xf0, 0x100 | SPURIOUS),
        (0x80, 0),
        (0x350, if bsp { 0x700 } else { 0x10000 }),
        (0x360, if bsp { 0x400 } else { 0x10000 }),
        (0x320, 0x10000 | TIMER),
        (0x370, 0x10000),
        (0x280, 0),
        (0xb0, 0),
    ] {
        store(offset, value);
    }
}
pub(super) unsafe fn send(apic: u32, vector: u32) -> bool {
    let _flags = SavedFlags::mask();
    if is_x2() {
        // Publish the sender's stores before the non-serializing ICR write.
        asm!("mfence; lfence", options(nostack, preserves_flags));
        wrmsr(0x830, (u64::from(apic) << 32) | u64::from(vector));
    } else {
        let mut idle = false;
        for _ in 0..1_000_000 {
            if load(0x300) & 0x1000 == 0 {
                idle = true;
                break;
            }
            local_irq::relax();
        }
        if !idle {
            return false;
        }
        store(0x310, apic << 24);
        store(0x300, vector);
    }
    true
}
