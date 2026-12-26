//! Physical PSCI entry, linked into the same Rust kernel image. Every branch
//! and address of its local vectors is PC-relative. There are deliberately
//! no high-half addresses, Rust calls, shared scheduler state or allocations.
use super::Context;
use core::{arch::global_asm, mem::offset_of};
extern "C" {
    static green_tea_arm_secondary_entry: u8;
    static green_tea_arm_secondary_end: u8;
}
pub(super) fn extent() -> (usize, usize) {
    (
        core::ptr::addr_of!(green_tea_arm_secondary_entry) as usize,
        core::ptr::addr_of!(green_tea_arm_secondary_end) as usize,
    )
}

global_asm!(r#"
    .section .text.arm_secondary,"ax"
    .balign 4096
    .global green_tea_arm_secondary_entry
    .type green_tea_arm_secondary_entry,%function
 green_tea_arm_secondary_entry:
    msr daifset, #0xf
    mrs x1, CurrentEL
    cmp x1, #4
    b.ne .Lap_park
    mrs x2, SCTLR_EL1
    tbnz x2,#0,.Lap_park
    tbnz x2,#2,.Lap_park
    tbnz x2,#12,.Lap_park
    tbnz x2,#25,.Lap_park
    mov x19,x0
    cbz x19,.Lap_park
    tst x19,#0xfff
    b.ne .Lap_park
    ldr x3,[x19,#{magic}]
    movz w4,#0x4150
    movk w4,#0x4754,lsl #16
    cmp x3,x4
    b.ne .Lap_park
    str x1,[x19,#{obs_el}]
    str x2,[x19,#{obs_sctlr}]
    ldr x25,[x19,#{conduit}]
    cmp x25,#1
    b.eq .Lap_conduit_ok
    cmp x25,#2
    b.ne .Lap_park
 .Lap_conduit_ok:
    mov x17,xzr                 // acknowledged timer token flag
    mov x18,xzr                 // admitted local GIC phase
    adr x9,.Lap_vectors
    msr VBAR_EL1,x9
    isb
    mrs x1,MPIDR_EL1
    movz x2,#0xffff
    movk x2,#0xff,lsl #16
    movk x2,#0xff,lsl #32
    and x1,x1,x2
    str x1,[x19,#{obs_aff}]
    ldr x3,[x19,#{target}]
    cmp x1,x3
    b.ne .Lap_bad_context
    ldr x3,[x19,#{stack_top}]
    add x4,x19,#2,lsl #12
    cmp x3,x4
    b.ne .Lap_bad_context
    msr SPSel,#1
    mov sp,x3
    mov x4,sp
    str x4,[x19,#{obs_sp}]
    msr TPIDR_EL1,x19
    mrs x4,TPIDR_EL1
    str x4,[x19,#{obs_tpidr}]
    cmp x4,x19
    b.ne .Lap_bad_context
    stp x19,x3,[sp,#-16]!
    ldp x5,x6,[sp],#16
    cmp x5,x19
    b.ne .Lap_bad_context
    cmp x6,x3
    b.ne .Lap_bad_context
    mov x4,#1
    str x4,[x19,#{state}]
    ldr x20,[x19,#{timer}]
    cmp x20,#16
    b.lo .Lap_bad_context
    cmp x20,#32
    b.hs .Lap_bad_context
    ldr x21,[x19,#{dist}]
    ldr x22,[x19,#{local}]
    ldr x24,[x19,#{kind}]
    cbz x21,.Lap_bad_context
    cbz x22,.Lap_bad_context
    tst x21,#0xfff
    b.ne .Lap_bad_context
    tst x22,#0xfff
    b.ne .Lap_bad_context
    mov w26,#1
    lsl w26,w26,w20
    msr CNTV_CTL_EL0,xzr
    isb
    cmp x24,#2
    b.eq .Lap_v2
    cmp x24,#3
    b.eq .Lap_v3
    b .Lap_bad_context

 // GICv2: only banked distributor word 0/PPI and this CPU interface.
 // Global distributor configuration remains owned by the BSP.
 .Lap_v2:
    ldr w1,[x21,#0xfe8]
    ubfx w1,w1,#4,#4
    cmp w1,#2
    b.ne .Lap_bad_gic
    ldr w1,[x21,#4]
    tbnz w1,#10,.Lap_bad_gic     // unsupported security state
    ldr w1,[x21,#0]
    tbz w1,#0,.Lap_bad_gic      // global enable from BSP
    mov x18,#2
    str wzr,[x22,#0]            // GICC_CTLR
    mov w1,#0xffff0000
    str w1,[x21,#0x180]         // banked local PPIs only
    dsb sy
    str w26,[x21,#0x280]        // clear timer pending
    str w26,[x21,#0x380]        // clear timer active
    ldr w1,[x21,#0x80]
    bic w1,w1,w26
    str w1,[x21,#0x80]         // Group0 in single security state
    mov x23,x21                // banked local register base
    bl .Lap_config_ppi
    cbz w0,.Lap_bad_gic
    mov w1,#0xff
    str w1,[x22,#4]             // GICC_PMR
    str wzr,[x22,#8]            // BPR
    mov w1,#1
    str w1,[x22,#0]
    dsb sy
    isb
    ldr w1,[x22,#0]
    tbz w1,#0,.Lap_bad_gic
    b .Lap_timer

 // GICv3: exact DT/affinity-discovered redistributor for this PE; no
 // writes to GICD_CTLR, global SPI configuration or the BSP redistributor.
 .Lap_v3:
    ldr w1,[x21,#0]
    tbz w1,#6,.Lap_bad_gic      // GICD_CTLR.DS
    tbz w1,#4,.Lap_bad_gic      // affinity routing enabled by BSP
    tbz w1,#1,.Lap_bad_gic      // Group1 enabled globally
    ldr w1,[x22,#8]
    tbnz w1,#1,.Lap_bad_gic     // no VLPIS geometry in this proof
    ldr w1,[x22,#12]
    ldr x2,[x19,#{target}]
    ubfx x3,x2,#32,#8
    lsl x3,x3,#24
    and x2,x2,#0x00ffffff
    orr x3,x3,x2
    cmp x1,x3
    b.ne .Lap_bad_gic
    mrs x1,ICC_SRE_EL1
    orr x1,x1,#1
    msr ICC_SRE_EL1,x1
    isb
    mrs x1,ICC_SRE_EL1
    tbz x1,#0,.Lap_bad_gic
    msr ICC_IGRPEN1_EL1,xzr
    isb
    mov x18,#3
    add x23,x22,#16,lsl #12     // GICR SGI page
    ldr w1,[x22,#0x14]
    bic w1,w1,#2
    str w1,[x22,#0x14]
    dsb sy
    mov x14,#0x200000
 .Lap_awake_wait:
    ldr w1,[x22,#0x14]
    tbz w1,#2,.Lap_awake
    subs x14,x14,#1
    b.ne .Lap_awake_wait
    b .Lap_bad_gic
 .Lap_awake:
    mov w1,#0xffff0000
    str w1,[x23,#0x180]
    dsb sy
    bl .Lap_rwp
    cbz w0,.Lap_bad_gic
    str w26,[x23,#0x280]
    str w26,[x23,#0x380]
    ldr w1,[x23,#0x80]
    orr w1,w1,w26
    str w1,[x23,#0x80]         // timer Group1
    bl .Lap_config_ppi
    cbz w0,.Lap_bad_gic
    bl .Lap_rwp
    cbz w0,.Lap_bad_gic
    mrs x1,ICC_CTLR_EL1
    bic x1,x1,#2               // EOI mode 0
    msr ICC_CTLR_EL1,x1
    mov x1,#0xff
    msr ICC_PMR_EL1,x1
    msr ICC_BPR1_EL1,xzr
    mov x1,#1
    msr ICC_IGRPEN1_EL1,x1
    isb
    mrs x1,ICC_IGRPEN1_EL1
    tbz x1,#0,.Lap_bad_gic
    b .Lap_timer

 // Local PPI setup helper, leaf routine, no shared memory or stack use.
 .Lap_config_ppi:
    ldr w1,[x23,#0xc04]
    sub w2,w20,#16
    lsl w2,w2,#1
    mov w3,#2
    lsl w3,w3,w2
    bic w1,w1,w3
    str w1,[x23,#0xc04]
    add x4,x23,#0x400
    mov w5,#0x80
    strb w5,[x4,x20]
    dsb sy
    ldr w1,[x23,#0xc04]
    tst w1,w3
    b.ne .Lap_helper_fail
    str w26,[x23,#0x100]
    dsb sy
    ldr w1,[x23,#0x100]
    str x1,[x19,#{enabled_before}]
    tst w1,w26
    b.eq .Lap_helper_fail
    mov w0,#1
    ret
 .Lap_helper_fail:
    mov w0,#0
    ret
 .Lap_rwp:
    mov x14,#0x200000
 .Lap_rwp_wait:
    ldr w1,[x22,#0]
    tbz w1,#3,.Lap_rwp_ok
    subs x14,x14,#1
    b.ne .Lap_rwp_wait
    mov w0,#0
    ret
 .Lap_rwp_ok:
    mov w0,#1
    ret

 // Real one-shot virtual timer, acknowledged with DAIF.I still masked.
 // No shared vector or scheduler dispatch. The CPU interface itself must
 // return the actual firmware-described PPI token, and ISTATUS must assert.
 .Lap_timer:
    mrs x28,CNTFRQ_EL0
    mov x1,#50                 // genuine 20ms timer pulse
    udiv x1,x28,x1
    cbz x1,.Lap_bad_timer
    mrs x27,CNTVCT_EL0
    adds x1,x27,x1
    b.cs .Lap_bad_timer
    msr CNTV_CVAL_EL0,x1
    mov x1,#1
    msr CNTV_CTL_EL0,x1
    isb
    mov x15,#0x400000
 .Lap_poll:
    cmp x18,#2
    b.ne .Lap_poll_v3
    ldr w29,[x22,#0xc]
    and w2,w29,#0x3ff
    b .Lap_poll_id
 .Lap_poll_v3:
    mrs x29,ICC_IAR1_EL1
    and w2,w29,#0x00ffffff
 .Lap_poll_id:
    cmp w2,#1020
    b.lo .Lap_ack
    cmp w2,#1023
    b.hi .Lap_ack
    mrs x1,CNTVCT_EL0
    sub x1,x1,x27
    cmp x1,x28
    b.hs .Lap_bad_timer
    subs x15,x15,#1
    b.ne .Lap_poll
    b .Lap_bad_timer
 .Lap_ack:
    mov x17,#1
    str x29,[x19,#{token}]
    cmp w2,w20
    b.ne .Lap_bad_timer
    mrs x1,CNTV_CTL_EL0
    str x1,[x19,#{timer_ctl}]
    mov x2,#5
    and x2,x1,x2
    cmp x2,#5
    b.ne .Lap_bad_timer
    mrs x1,CNTVCT_EL0
    sub x1,x1,x27
    str x1,[x19,#{elapsed}]
    cbz x1,.Lap_bad_timer
    cmp x1,x28
    b.hs .Lap_bad_timer
    mov x16,#2                  // successful hardware proof
    b .Lap_cleanup
 .Lap_bad_context:
    mov x16,#0x101
    b .Lap_cleanup
 .Lap_bad_gic:
    mov x16,#0x102
    b .Lap_cleanup
 .Lap_bad_timer:
    mov x16,#0x103
    b .Lap_cleanup

 // Stop the actual timer before EOI. Only the exact acknowledged token
 // is deactivated. Disable just this PE's timer and this CPU interface.
 .Lap_cleanup:
    msr CNTV_CTL_EL0,xzr
    dsb sy
    isb
    cmp x18,#2
    b.eq .Lap_clean_v2
    cmp x18,#3
    b.eq .Lap_clean_v3
    b .Lap_poweroff
 .Lap_clean_v2:
    cbz x17,.Lap_v2_mask
    str w29,[x22,#0x10]
 .Lap_v2_mask:
    str w26,[x21,#0x180]
    str w26,[x21,#0x280]
    str wzr,[x22,#0]
    dsb sy
    ldr w1,[x21,#0x100]
    str x1,[x19,#{enabled_after}]
    tst w1,w26
    b.ne .Lap_cleanup_failed
    b .Lap_poweroff
 .Lap_clean_v3:
    cbz x17,.Lap_v3_mask
    msr ICC_EOIR1_EL1,x29
    isb
 .Lap_v3_mask:
    msr ICC_IGRPEN1_EL1,xzr
    isb
    str w26,[x23,#0x180]
    str w26,[x23,#0x280]
    dsb sy
    bl .Lap_rwp
    cbz w0,.Lap_cleanup_failed
    ldr w1,[x23,#0x100]
    str x1,[x19,#{enabled_after}]
    tst w1,w26
    b.ne .Lap_cleanup_failed
    ldr w1,[x22,#0x14]
    orr w1,w1,#2                // GICR_WAKER ProcessorSleep
    str w1,[x22,#0x14]
    dsb sy
    mov x14,#0x200000
 .Lap_sleep_wait:
    ldr w1,[x22,#0x14]
    tbnz w1,#2,.Lap_poweroff
    subs x14,x14,#1
    b.ne .Lap_sleep_wait
 .Lap_cleanup_failed:
    mov x16,#0x104
    b .Lap_poweroff

 // A physical exception must never enter the BSP vector/allocator. Record
 // actual syndrome and stop attempting the faulting device/register access.
 .Lap_trap:
    msr daifset,#0xf
    mrs x1,ESR_EL1
    str x1,[x19,#{esr}]
    mrs x1,FAR_EL1
    str x1,[x19,#{far}]
    mov x16,#0x105
    b .Lap_poweroff
 .Lap_poweroff:
    cmp x16,#2
    b.ne .Lap_record
    ldr x1,[x19,#{cookie}]
    str x1,[x19,#{ret_cookie}]
 .Lap_record:
    str x16,[x19,#{state}]
    dsb sy
    movz w0,#2
    movk w0,#0x8400,lsl #16     // PSCI_CPU_OFF SMC32/HVC32
    mov x1,xzr
    mov x2,xzr
    mov x3,xzr
    cmp x25,#1
    b.ne .Lap_off_smc
    hvc #0
    b .Lap_off_returned
 .Lap_off_smc:
    smc #0
 .Lap_off_returned:
    // CPU_OFF success never returns. A returned error leaves these pages
    // permanently reserved by the BSP, not recycled beneath a live PE.
    str x0,[x19,#{off_result}]
    mov x1,#0x106
    str x1,[x19,#{state}]
    dsb sy
 .Lap_park:
    wfe
    b .Lap_park
    .size green_tea_arm_secondary_entry, .-green_tea_arm_secondary_entry
    .balign 2048
 .Lap_vectors:
    .rept 16
        b .Lap_trap
        .space 124
    .endr
    .global green_tea_arm_secondary_end
 green_tea_arm_secondary_end:
 "#,
 magic=const offset_of!(Context,magic),target=const offset_of!(Context,target),stack_top=const offset_of!(Context,stack_top),conduit=const offset_of!(Context,conduit),kind=const offset_of!(Context,kind),dist=const offset_of!(Context,dist),local=const offset_of!(Context,local),timer=const offset_of!(Context,timer),cookie=const offset_of!(Context,cookie),state=const offset_of!(Context,state),obs_aff=const offset_of!(Context,observed_affinity),obs_sp=const offset_of!(Context,observed_sp),obs_tpidr=const offset_of!(Context,observed_tpidr),obs_el=const offset_of!(Context,observed_el),obs_sctlr=const offset_of!(Context,observed_sctlr),enabled_before=const offset_of!(Context,enabled_before),enabled_after=const offset_of!(Context,enabled_after),token=const offset_of!(Context,token),elapsed=const offset_of!(Context,elapsed),timer_ctl=const offset_of!(Context,timer_ctl),ret_cookie=const offset_of!(Context,returned_cookie),esr=const offset_of!(Context,esr),far=const offset_of!(Context,far),off_result=const offset_of!(Context,off_result)
);
