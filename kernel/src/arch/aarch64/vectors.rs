//! EL1h and lower-AArch64 exception vectors. The early IRQ handler uses no
//! task switching. Save the complete integer/SIMD register set across Rust.
//! The opt-in EL0 probe exposes one exception at a time to a trusted kernel
//! continuation. Ordinary task admission and scheduling remain separate.
use core::{
    arch::{asm, global_asm},
    mem::offset_of,
    sync::atomic::AtomicU32,
};

#[repr(C, align(16))]
pub(crate) struct ExceptionFrame {
    pub(crate) x: [u64; 31],
    pub(crate) sp_el0: u64,
    pub(crate) elr: u64,
    pub(crate) spsr: u64,
    pub(crate) esr: u64,
    pub(crate) far: u64,
    fpcr: u64,
    fpsr: u64,
    simd: [[u64; 2]; 32],
    tpidr_el0: u64,
    tpidrro_el0: u64,
}
const _: () = {
    assert!(core::mem::size_of::<ExceptionFrame>() == 832);
    assert!(offset_of!(ExceptionFrame, sp_el0) == 248);
    assert!(offset_of!(ExceptionFrame, elr) == 256);
    assert!(offset_of!(ExceptionFrame, spsr) == 264);
    assert!(offset_of!(ExceptionFrame, esr) == 272);
    assert!(offset_of!(ExceptionFrame, far) == 280);
    assert!(offset_of!(ExceptionFrame, fpcr) == 288);
    assert!(offset_of!(ExceptionFrame, fpsr) == 296);
    assert!(offset_of!(ExceptionFrame, simd) == 304);
    assert!(offset_of!(ExceptionFrame, tpidr_el0) == 816);
    assert!(offset_of!(ExceptionFrame, tpidrro_el0) == 824);
};

global_asm!(
    r#"
    .section .text.green_tea_vectors,"ax",%progbits
    .p2align 11
    .global green_tea_arm_vectors
green_tea_arm_vectors:
    b green_tea_vector_park
    .balign 128
    b green_tea_vector_park
    .balign 128
    b green_tea_vector_park
    .balign 128
    b green_tea_vector_park
    .balign 128
    b green_tea_vector_sync
    .balign 128
    b green_tea_vector_irq
    .balign 128
    b green_tea_vector_sync
    .balign 128
    b green_tea_vector_sync
    .balign 128
    .if {el0}
    b green_tea_lower_sync
    .else
    b green_tea_vector_sync
    .endif
    .balign 128
    .if {el0}
    b green_tea_lower_irq
    .else
    b green_tea_vector_irq
    .endif
    .balign 128
    .if {el0}
    b green_tea_lower_fiq
    .else
    b green_tea_vector_sync
    .endif
    .balign 128
    .if {el0}
    b green_tea_lower_serror
    .else
    b green_tea_vector_sync
    .endif
    .balign 128
    b green_tea_vector_park
    .balign 128
    b green_tea_vector_park
    .balign 128
    b green_tea_vector_park
    .balign 128
    b green_tea_vector_park
    .balign 2048
    .macro save_frame
    sub sp, sp, #832
    stp x0, x1, [sp, #0]
    stp x2, x3, [sp, #16]
    stp x4, x5, [sp, #32]
    stp x6, x7, [sp, #48]
    stp x8, x9, [sp, #64]
    stp x10, x11, [sp, #80]
    stp x12, x13, [sp, #96]
    stp x14, x15, [sp, #112]
    stp x16, x17, [sp, #128]
    stp x18, x19, [sp, #144]
    stp x20, x21, [sp, #160]
    stp x22, x23, [sp, #176]
    stp x24, x25, [sp, #192]
    stp x26, x27, [sp, #208]
    stp x28, x29, [sp, #224]
    str x30, [sp, #240]
    mrs x0, sp_el0
    str x0, [sp, #248]
    mrs x0, elr_el1
    str x0, [sp, #256]
    mrs x0, spsr_el1
    str x0, [sp, #264]
    mrs x0, esr_el1
    str x0, [sp, #272]
    mrs x0, far_el1
    str x0, [sp, #280]
    mrs x0, fpcr
    str x0, [sp, #288]
    mrs x0, fpsr
    str x0, [sp, #296]
    stp q0, q1, [sp, #304]
    stp q2, q3, [sp, #336]
    stp q4, q5, [sp, #368]
    stp q6, q7, [sp, #400]
    stp q8, q9, [sp, #432]
    stp q10, q11, [sp, #464]
    stp q12, q13, [sp, #496]
    stp q14, q15, [sp, #528]
    stp q16, q17, [sp, #560]
    stp q18, q19, [sp, #592]
    stp q20, q21, [sp, #624]
    stp q22, q23, [sp, #656]
    stp q24, q25, [sp, #688]
    stp q26, q27, [sp, #720]
    stp q28, q29, [sp, #752]
    stp q30, q31, [sp, #784]
    mrs x0, tpidr_el0
    str x0, [sp, #816]
    mrs x0, tpidrro_el0
    str x0, [sp, #824]
    .endm
    .macro restore_frame
    ldr x0, [sp, #816]
    msr tpidr_el0, x0
    ldr x0, [sp, #824]
    msr tpidrro_el0, x0
    ldr x0, [sp, #248]
    msr sp_el0, x0
    ldr x0, [sp, #256]
    msr elr_el1, x0
    ldr x0, [sp, #264]
    msr spsr_el1, x0
    ldr x0, [sp, #288]
    msr fpcr, x0
    ldr x0, [sp, #296]
    msr fpsr, x0
    ldp q0, q1, [sp, #304]
    ldp q2, q3, [sp, #336]
    ldp q4, q5, [sp, #368]
    ldp q6, q7, [sp, #400]
    ldp q8, q9, [sp, #432]
    ldp q10, q11, [sp, #464]
    ldp q12, q13, [sp, #496]
    ldp q14, q15, [sp, #528]
    ldp q16, q17, [sp, #560]
    ldp q18, q19, [sp, #592]
    ldp q20, q21, [sp, #624]
    ldp q22, q23, [sp, #656]
    ldp q24, q25, [sp, #688]
    ldp q26, q27, [sp, #720]
    ldp q28, q29, [sp, #752]
    ldp q30, q31, [sp, #784]
    ldp x0, x1, [sp, #0]
    ldp x2, x3, [sp, #16]
    ldp x4, x5, [sp, #32]
    ldp x6, x7, [sp, #48]
    ldp x8, x9, [sp, #64]
    ldp x10, x11, [sp, #80]
    ldp x12, x13, [sp, #96]
    ldp x14, x15, [sp, #112]
    ldp x16, x17, [sp, #128]
    ldp x18, x19, [sp, #144]
    ldp x20, x21, [sp, #160]
    ldp x22, x23, [sp, #176]
    ldp x24, x25, [sp, #192]
    ldp x26, x27, [sp, #208]
    ldp x28, x29, [sp, #224]
    ldr x30, [sp, #240]
    add sp, sp, #832
    .endm
green_tea_vector_irq:
    save_frame
    mov x0, sp
    bl green_tea_arm_irq_dispatch
    restore_frame
    eret
green_tea_vector_sync:
    msr daifset, #15
    save_frame
    mov x0, sp
    bl green_tea_arm_exception_fatal
green_tea_vector_park:
    msr daifset, #15
1:  dsb sy
    wfi
    b 1b
    .global green_tea_arm_wait_probe
    .type green_tea_arm_wait_probe, %function
green_tea_arm_wait_probe:
    mov x3, #0x5234
    movi v0.16b, #0xa5
    movz x8, #0xe100
    movk x8, #0x05f5, lsl #16
    msr daifclr, #2
    isb
2:  ldar w4, [x0]
    cmp w4, w1
    b.ne 3f
    isb
    mrs x5, cntvct_el0
    cmp x5, x2
    b.hs 4f
    subs x8, x8, #1
    b.eq 4f
    yield
    b 2b
3:  mov w7, #0
    b 5f
4:  mov w7, #1
5:  msr daifset, #2
    isb
    mov x6, #0x5234
    cmp x3, x6
    b.ne 6f
    umov w4, v0.b[15]
    cmp w4, #0xa5
    b.ne 6f
    mov w0, w7
    ret
6:  mov w0, #2
    ret
    .size green_tea_arm_wait_probe, .-green_tea_arm_wait_probe
    .if {el0}
    // Probe continuity record (304 B): callee-saved x19..x30+q8..q15,
    // frame pointer/roots, SP_EL0, TLS, FPCR, FPSR and platform x18.
    .macro switch_ttbr0 reg
    dsb sy
    msr ttbr0_el1, \reg
    isb
    tlbi vmalle1is
    dsb sy
    isb
    .endm
    .global green_tea_arm_enter_el0
    .type green_tea_arm_enter_el0, %function
green_tea_arm_enter_el0:
    sub sp, sp, #304
    stp x19,x20,[sp,#0]
    stp x21,x22,[sp,#16]
    stp x23,x24,[sp,#32]
    stp x25,x26,[sp,#48]
    stp x27,x28,[sp,#64]
    stp x29,x30,[sp,#80]
    stp q8,q9,[sp,#96]
    stp q10,q11,[sp,#128]
    stp q12,q13,[sp,#160]
    stp q14,q15,[sp,#192]
    str x0,[sp,#224]
    str x1,[sp,#232]
    str x2,[sp,#240]
    mrs x3,sp_el0
    str x3,[sp,#248]
    mrs x3,tpidr_el0
    str x3,[sp,#256]
    mrs x3,tpidrro_el0
    str x3,[sp,#264]
    mrs x3,fpcr
    str x3,[sp,#272]
    mrs x3,fpsr
    str x3,[sp,#280]
    str x18,[sp,#288]
    adrp x9,GREEN_TEA_ARM_ACTIVE
    add x9,x9,:lo12:GREEN_TEA_ARM_ACTIVE
    mov x10,sp
    stlr x10,[x9]
    sub sp,sp,#832
    mov x9,sp
    mov x10,x0
    mov x11,#104
7:  ldr x12,[x10],#8
    str x12,[x9],#8
    subs x11,x11,#1
    b.ne 7b
    switch_ttbr0 x1
    restore_frame
    eret
    .size green_tea_arm_enter_el0, .-green_tea_arm_enter_el0
green_tea_lower_sync:
    msr daifset,#15
    save_frame
    mov w12,#1
    b green_tea_lower_leave
green_tea_lower_irq:
    msr daifset,#15
    save_frame
    mov w12,#2
    b green_tea_lower_leave
green_tea_lower_fiq:
    msr daifset,#15
    save_frame
    mov w12,#3
    b green_tea_lower_leave
green_tea_lower_serror:
    msr daifset,#15
    save_frame
    mov w12,#4
green_tea_lower_leave:
    // Only the exact EL1 continuation published immediately before ERET
    // may be used. No EL0 register is trusted for a kernel branch/pointer.
    add x11,sp,#832
    adrp x9,GREEN_TEA_ARM_ACTIVE
    add x9,x9,:lo12:GREEN_TEA_ARM_ACTIVE
    ldar x10,[x9]
    cmp x10,x11
    b.ne green_tea_vector_park
    mrs x10,ttbr0_el1
    ldr x13,[x11,#232]
    cmp x10,x13
    b.ne green_tea_vector_park
    ldr x13,[x11,#240]
    switch_ttbr0 x13
    // Return the entire user frame through the high-half kernel buffer,
    // now using the original kernel root, before reclaiming user tables.
    ldr x10,[x11,#224]
    mov x13,sp
    mov x14,#104
8:  ldr x15,[x13],#8
    str x15,[x10],#8
    subs x14,x14,#1
    b.ne 8b
    stlr xzr,[x9]
    mov sp,x11
    ldr x3,[sp,#248]
    msr sp_el0,x3
    ldr x3,[sp,#256]
    msr tpidr_el0,x3
    ldr x3,[sp,#264]
    msr tpidrro_el0,x3
    ldr x3,[sp,#272]
    msr fpcr,x3
    ldr x3,[sp,#280]
    msr fpsr,x3
    ldr x18,[sp,#288]
    ldp q8,q9,[sp,#96]
    ldp q10,q11,[sp,#128]
    ldp q12,q13,[sp,#160]
    ldp q14,q15,[sp,#192]
    ldp x19,x20,[sp,#0]
    ldp x21,x22,[sp,#16]
    ldp x23,x24,[sp,#32]
    ldp x25,x26,[sp,#48]
    ldp x27,x28,[sp,#64]
    ldp x29,x30,[sp,#80]
    add sp,sp,#304
    mov w0,w12
    ret
    .endif
"#,
    el0 = const cfg!(feature="arm-el0-probe") as u32,
);

extern "C" {
    static green_tea_arm_vectors: u8;
    fn green_tea_arm_wait_probe(count: *const u32, previous: u32, deadline: u64) -> u32;
}

/// SAFETY: single boot CPU, EL1h stack valid and IRQs masked, before device
/// delivery. The vector table is linked into executable kernel text.
pub(crate) unsafe fn install() -> Result<(), (u64, u64, usize, usize)> {
    let sp_sel: u64;
    let features: u64;
    let cpacr: u64;
    let daif: u64;
    asm!("mrs {}, SPSel", out(reg) sp_sel, options(nomem, nostack));
    asm!("mrs {}, ID_AA64PFR0_EL1", out(reg) features, options(nomem, nostack));
    let addr = core::ptr::addr_of!(green_tea_arm_vectors) as usize;
    asm!("mrs {}, DAIF", out(reg)daif, options(nomem,nostack));
    if sp_sel > 1
        || daif & 0x3c0 != 0x3c0
        || (features >> 16) & 0xf == 0xf
        || (features >> 20) & 0xf == 0xf
    {
        return Err((sp_sel, features, addr, 0));
    }
    if sp_sel == 0 {
        // Limine may hand over on SP_EL0 (EL1t). With all DAIF bits masked
        // move the *same* owned stack pointer into SP_EL1 before exposing
        // it to asynchronous exceptions, then clear stale SP_EL0.
        asm!("mov x9, sp", "msr SPSel, #1", "mov sp, x9",
            "msr SP_EL0, xzr", "isb", out("x9") _, options(nostack));
    }
    // The Rust target permits SIMD. Preserve it in the vector frame and
    // ensure the privileged FP instructions are enabled before delivery.
    asm!("mrs {}, CPACR_EL1", out(reg) cpacr, options(nomem, nostack));
    asm!("msr CPACR_EL1, {}", "isb", in(reg) (cpacr | (1 << 20)), options(nostack));
    if addr & 0x7ff != 0 {
        return Err((sp_sel, features, addr, 0));
    }
    asm!("msr VBAR_EL1, {}", "isb", in(reg) addr, options(nostack));
    let actual: usize;
    asm!("mrs {}, VBAR_EL1", out(reg) actual, options(nomem, nostack));
    if actual == addr {
        Ok(())
    } else {
        Err((sp_sel, features, addr, actual))
    }
}

/// Native delivery proof: enable IRQs with live caller-saved GPR/SIMD
/// sentinels, wait on actual count or counter deadline, then mask again.
pub(crate) unsafe fn wait_probe(count: &AtomicU32, previous: u32, deadline: u64) -> bool {
    green_tea_arm_wait_probe(count.as_ptr(), previous, deadline) == 0
}

#[cfg(feature = "arm-el0-probe")]
#[repr(C, align(16))]
struct KernelContinuation {
    callee_gprs: [u64; 12],     // x19..x30
    callee_simd: [[u64; 2]; 8], // q8..q15
    output_frame: u64,
    user_root: u64,
    boot_root: u64,
    sp_el0: u64,
    tpidr_el0: u64,
    tpidrro_el0: u64,
    fpcr: u64,
    fpsr: u64,
    platform_x18: u64,
}
#[cfg(feature = "arm-el0-probe")]
const _: () = {
    assert!(core::mem::size_of::<KernelContinuation>() == 304);
    assert!(offset_of!(KernelContinuation, callee_simd) == 96);
    assert!(offset_of!(KernelContinuation, output_frame) == 224);
    assert!(offset_of!(KernelContinuation, user_root) == 232);
    assert!(offset_of!(KernelContinuation, boot_root) == 240);
    assert!(offset_of!(KernelContinuation, sp_el0) == 248);
    assert!(offset_of!(KernelContinuation, tpidr_el0) == 256);
    assert!(offset_of!(KernelContinuation, tpidrro_el0) == 264);
    assert!(offset_of!(KernelContinuation, fpcr) == 272);
    assert!(offset_of!(KernelContinuation, fpsr) == 280);
    assert!(offset_of!(KernelContinuation, platform_x18) == 288);
};

#[cfg(feature = "arm-el0-probe")]
#[no_mangle]
static GREEN_TEA_ARM_ACTIVE: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);

#[cfg(feature = "arm-el0-probe")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrapKind {
    Sync,
    Irq,
    Fiq,
    SError,
}

#[cfg(feature = "arm-el0-probe")]
extern "C" {
    fn green_tea_arm_enter_el0(
        frame: *mut ExceptionFrame,
        user_root: usize,
        boot_root: usize,
    ) -> u32;
}

#[cfg(feature = "arm-el0-probe")]
impl ExceptionFrame {
    /// Start with zeroed architectural registers, no leaked kernel pointers.
    /// The caller validates page mappings and the exact ELF entry/stack.
    pub(crate) fn new_user(entry: usize, stack: usize, args: [u64; 6]) -> Self {
        let mut x = [0; 31];
        x[..6].copy_from_slice(&args);
        Self {
            x,
            sp_el0: stack as u64,
            elr: entry as u64,
            spsr: 0x340,
            esr: 0,
            far: 0,
            fpcr: 0,
            fpsr: 0,
            simd: [[0; 2]; 32],
            tpidr_el0: 0,
            tpidrro_el0: 0,
        }
    }
}

/// Enter one bounded *private* user execution slice. ERET returns through the
/// lower-AArch64 vectors to the exact saved EL1 continuation. No general
/// syscall policy or task scheduling is implemented here.
///
/// SAFETY: caller exclusively owns this BSP, active exception vectors and
/// timer watchdog; IRQ/FIQ/SError/debug masked on EL1; user_root is an owned
/// isolated TTBR0 address space with validated executable entry and stack;
/// frame lives in persistent kernel high memory. Never retire either root
/// until this function has returned with the original root restored.
#[cfg(feature = "arm-el0-probe")]
pub(crate) unsafe fn run_el0(
    frame: &mut ExceptionFrame,
    user_root: usize,
    boot_root: usize,
) -> Option<TrapKind> {
    use core::sync::atomic::Ordering;
    let active_root: usize;
    let mask: u64;
    let sp_sel: u64;
    let vbar: usize;
    asm!("mrs {}, VBAR_EL1",out(reg)vbar,options(nomem,nostack));
    asm!("mrs {}, TTBR0_EL1",out(reg)active_root,options(nomem,nostack));
    asm!("mrs {}, DAIF",out(reg)mask,options(nomem,nostack));
    asm!("mrs {}, SPSel",out(reg)sp_sel,options(nomem,nostack));
    let valid_root = |pa: usize| pa != 0 && pa < 1usize << 48 && pa & 0xfff == 0;
    let start = 0x200000u64;
    let end = 0x0000_8000_0000_0000u64;
    if !valid_root(user_root)
        || !valid_root(boot_root)
        || user_root == boot_root
        || active_root != boot_root
        || sp_sel != 1
        || vbar != core::ptr::addr_of!(green_tea_arm_vectors) as usize
        || mask & 0x3c0 != 0x3c0
        || GREEN_TEA_ARM_ACTIVE.load(Ordering::Acquire) != 0
        || frame.elr < start
        || frame.elr >= end
        || frame.elr & 3 != 0
        || frame.sp_el0 < start
        || frame.sp_el0 > end
        || frame.sp_el0 & 15 != 0
    {
        return None;
    }
    // Only EL0t. Preserve arithmetic flags for SVC resume; IRQ deliberately
    // unmasked so the already-armed watchdog can preempt a looping fixture.
    frame.spsr = (frame.spsr & 0xf000_0000) | 0x340;
    // A user loop must not be able to mask its own deadline or reprogram
    // the EL1 virtual timer. Firmware may leave user timer/mask access
    // enabled; explicitly clear those control bits for this private slice.
    const EL0_TIMER_ACCESS: u64 = (1 << 9) | (1 << 8) | (1 << 1) | 1;
    const USER_MASK_ACCESS: u64 = 1 << 9; // SCTLR_EL1.UMA
    let cntkctl: u64;
    let sctlr: u64;
    asm!("mrs {}, CNTKCTL_EL1",out(reg)cntkctl,options(nomem,nostack));
    asm!("mrs {}, SCTLR_EL1",out(reg)sctlr,options(nomem,nostack));
    asm!("msr CNTKCTL_EL1, {timer}","msr SCTLR_EL1, {control}","isb",
        timer=in(reg)(cntkctl&!EL0_TIMER_ACCESS),control=in(reg)(sctlr&!USER_MASK_ACCESS),options(nostack));
    let observed_timer: u64;
    let observed_control: u64;
    asm!("mrs {}, CNTKCTL_EL1",out(reg)observed_timer,options(nomem,nostack));
    asm!("mrs {}, SCTLR_EL1",out(reg)observed_control,options(nomem,nostack));
    if observed_timer & EL0_TIMER_ACCESS != 0 || observed_control & USER_MASK_ACCESS != 0 {
        asm!("msr CNTKCTL_EL1, {timer}","msr SCTLR_EL1, {control}","isb",
              timer=in(reg)cntkctl,control=in(reg)sctlr,options(nostack));
        return None;
    }
    let outcome = green_tea_arm_enter_el0(frame, user_root, boot_root);
    // Exact kernel continuation restored with IRQs masked. Recover original
    // firmware permissions only for the privileged caller state.
    asm!("msr CNTKCTL_EL1, {timer}","msr SCTLR_EL1, {control}","isb",
        timer=in(reg)cntkctl,control=in(reg)sctlr,options(nostack));
    let actual: usize;
    asm!("mrs {}, TTBR0_EL1",out(reg)actual,options(nomem,nostack));
    assert_eq!(actual, boot_root);
    assert_eq!(GREEN_TEA_ARM_ACTIVE.load(Ordering::Acquire), 0);
    Some(match outcome {
        1 => TrapKind::Sync,
        2 => TrapKind::Irq,
        3 => TrapKind::Fiq,
        4 => TrapKind::SError,
        _ => return None,
    })
}
