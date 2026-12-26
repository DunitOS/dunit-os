//! Physical PSCI entry, linked into the same Rust kernel image. Every branch
//! and address of its local vectors is PC-relative. There are deliberately
//! no external Rust calls, shared scheduler state or allocations. Optional
//! independently mapped high aliases are supplied by the actual AP owner.
use super::{Context, El0AltContext, El0TimerContext, El0TimerTrial, Handshake};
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
    ldr x1,[x19,#{ap_low}]
    cbz x1,.Lap_after_mmu
    // Independently populated, PoC-cleaned physical translation roots.
    // All current instruction/context/stack addresses are identity mapped
    // before enabling translation. Never install BSP TTBR1.
    ldr x2,[x19,#{ap_high}]
    ldr x3,[x19,#{ap_tcr}]
    ldr x4,[x19,#{ap_mair}]
    cbz x2,.Lap_bad_mmu
    dsb sy
    msr MAIR_EL1,x4
    msr TCR_EL1,x3
    msr TTBR0_EL1,x1
    msr TTBR1_EL1,x2
    isb
    tlbi vmalle1                // local to this AP, not BSP broadcast
    dsb sy
    isb
    ic iallu
    dsb sy
    isb
    mrs x3,SCTLR_EL1
    orr x3,x3,#1
    orr x3,x3,#4
    orr x3,x3,#0x1000
    msr SCTLR_EL1,x3
    isb
    mrs x3,SCTLR_EL1
    str x3,[x19,#{obs_ap_sctlr}]
    mrs x1,TTBR0_EL1
    str x1,[x19,#{obs_low}]
    mrs x2,TTBR1_EL1
    str x2,[x19,#{obs_high}]
    mrs x1,TCR_EL1
    str x1,[x19,#{obs_tcr}]
    mrs x2,MAIR_EL1
    str x2,[x19,#{obs_mair}]
    adr x9,.Lap_high_entry
    ldr x10,[x19,#{code_phys}]
    sub x9,x9,x10
    ldr x10,[x19,#{code_high}]
    add x9,x9,x10
    br x9
 .Lap_high_entry:
    adr x9,.Lap_vectors
    msr VBAR_EL1,x9
    isb
    adr x9,.Lap_high_entry
    str x9,[x19,#{obs_high_pc}]
    // Actual AT witnesses: RX code read maps its exact physical bytes,
    // writes to it fault; high context and stack map the owned data,
    // EL0 is denied, and the high stack guard is genuinely absent.
    ldr x1,[x19,#{code_high}]
    at s1e1r,x1
    isb
    mrs x3,PAR_EL1
    tbnz x3,#0,.Lap_bad_mmu
    and x3,x3,#0x0000fffffffff000
    ldr x2,[x19,#{code_phys}]
    cmp x3,x2
    b.ne .Lap_bad_mmu
    at s1e1w,x1
    isb
    mrs x3,PAR_EL1
    tbz x3,#0,.Lap_bad_mmu
    ldr x1,[x19,#{ctx_high}]
    at s1e1w,x1
    isb
    mrs x3,PAR_EL1
    tbnz x3,#0,.Lap_bad_mmu
    and x3,x3,#0x0000fffffffff000
    ldr x2,[x19,#{arena_phys}]
    cmp x3,x2
    b.ne .Lap_bad_mmu
    at s1e0r,x1
    isb
    mrs x3,PAR_EL1
    tbz x3,#0,.Lap_bad_mmu
    ldr x1,[x19,#{stack_high_top}]
    sub x1,x1,#1
    at s1e1w,x1
    isb
    mrs x3,PAR_EL1
    tbnz x3,#0,.Lap_bad_mmu
    and x3,x3,#0x0000fffffffff000
    add x2,x2,#1,lsl#12
    cmp x3,x2
    b.ne .Lap_bad_mmu
    ldr x1,[x19,#{guard_high}]
    at s1e1r,x1
    isb
    mrs x3,PAR_EL1
    tbz x3,#0,.Lap_bad_mmu
    ldr x1,[x19,#{handshake_high}]
    at s1e1w,x1
    isb
    mrs x3,PAR_EL1
    tbnz x3,#0,.Lap_bad_mmu
    and x3,x3,#0x0000fffffffff000
    add x2,x2,#1,lsl#12
    cmp x3,x2
    b.ne .Lap_bad_mmu
    at s1e0w,x1
    isb
    mrs x3,PAR_EL1
    tbz x3,#0,.Lap_bad_mmu
    // Optional distinct one-page Rust service: verify actual AP-local
    // RX translation and denial of writes/user access before calling.
    ldr x1,[x19,#{rust_entry}]
    cbz x1,.Lap_no_compute_mapping
    at s1e1r,x1
    isb
    mrs x3,PAR_EL1
    tbnz x3,#0,.Lap_bad_mmu
    and x3,x3,#0x0000fffffffff000
    ldr x2,[x19,#{rust_phys}]
    cmp x3,x2
    b.ne .Lap_bad_mmu
    at s1e1w,x1
    isb
    mrs x3,PAR_EL1
    tbz x3,#0,.Lap_bad_mmu
    at s1e0r,x1
    isb
    mrs x3,PAR_EL1
    tbz x3,#0,.Lap_bad_mmu
    mov x2,#1
    str x2,[x19,#{rust_checks}]
 .Lap_no_compute_mapping:
    ldr x1,[x19,#{atomic_shared_va}]
    cbz x1,.Lap_no_shared_mapping
    at s1e1w,x1
    isb
    mrs x3,PAR_EL1
    tbnz x3,#0,.Lap_bad_mmu
    and x3,x3,#0x0000fffffffff000
    ldr x2,[x19,#{atomic_shared_phys}]
    cmp x3,x2
    b.ne .Lap_bad_mmu
    at s1e0r,x1
    isb
    mrs x3,PAR_EL1
    tbz x3,#0,.Lap_bad_mmu
    mov x2,#1
    str x2,[x19,#{atomic_checks}]
 .Lap_no_shared_mapping:
    ldr x1,[x19,#{child_control_va}]
    cbz x1,.Lap_no_child_mapping
    at s1e1w,x1
    isb
    mrs x3,PAR_EL1
    tbnz x3,#0,.Lap_bad_mmu
    and x3,x3,#0x0000fffffffff000
    ldr x2,[x19,#{child_control_phys}]
    cmp x3,x2
    b.ne .Lap_bad_mmu
    at s1e0r,x1
    isb
    mrs x3,PAR_EL1
    tbz x3,#0,.Lap_bad_mmu
    ldr x1,[x19,#{child_data_va}]
    ldr x2,[x19,#{child_data_phys}]
    ldr x5,[x19,#{atomic_count}]
    cmp x5,#2
    b.lo .Lap_bad_mmu
    cmp x5,#7
    b.hi .Lap_bad_mmu
 .Lap_child_map_check:
    at s1e1w,x1
    isb
    mrs x3,PAR_EL1
    tbnz x3,#0,.Lap_bad_mmu
    and x3,x3,#0x0000fffffffff000
    cmp x3,x2
    b.ne .Lap_bad_mmu
    at s1e0r,x1
    isb
    mrs x3,PAR_EL1
    tbz x3,#0,.Lap_bad_mmu
    add x1,x1,#1,lsl#12
    add x2,x2,#1,lsl#12
    subs x5,x5,#1
    b.ne .Lap_child_map_check
    mov x2,#1
    str x2,[x19,#{child_checks}]
 .Lap_no_child_mapping:
    // Switch to the actual high-half stack and CPU-local alias.
    ldr x3,[x19,#{stack_high_top}]
    ldr x19,[x19,#{ctx_high}]
    mov sp,x3
    msr TPIDR_EL1,x19
    mrs x4,TPIDR_EL1
    cmp x4,x19
    b.ne .Lap_bad_mmu
    str x4,[x19,#{obs_high_tpidr}]
    mov x4,sp
    str x4,[x19,#{obs_high_sp}]
    stp x19,x3,[sp,#-16]!
    ldp x5,x6,[sp],#16
    cmp x5,x19
    b.ne .Lap_bad_mmu
    cmp x6,x3
    b.ne .Lap_bad_mmu
    mov x1,#0x3f
    str x1,[x19,#{ap_checks}]
 .Lap_after_mmu:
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
    bl .Lap_config_ipi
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
    b .Lap_before_timer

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
    bl .Lap_config_ipi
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
    b .Lap_before_timer

 // Directed private SGI1 admission in this PE only; physical-only proof
 // leaves its original SGI configuration alone.
 .Lap_config_ipi:
    ldr x1,[x19,#{ap_low}]
    cbz x1,.Lap_ipi_config_ok
    ldr w1,[x23,#0x80]
    cmp x18,#2
    b.ne .Lap_ipi_config_v3
    bic w1,w1,#2
    str w1,[x23,#0x80]
    mov w1,#0xff00
    str w1,[x23,#0xf10]         // banked CPENDSGIR0, SGI1 only
    b .Lap_ipi_config_common
 .Lap_ipi_config_v3:
    orr w1,w1,#2
    str w1,[x23,#0x80]
    mov w1,#2
    str w1,[x23,#0x280]
 .Lap_ipi_config_common:
    mov w1,#0x80
    strb w1,[x23,#0x401]
    mov w1,#2
    str w1,[x23,#0x100]
    dsb sy
    ldr w1,[x23,#0x100]
    tbz w1,#1,.Lap_helper_fail
 .Lap_ipi_config_ok:
    mov w0,#1
    ret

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

 // After the actual AP high-half root and local GIC are ready, publish
 // one dedicated cache-cleaned handshake page. The BSP sends one
 // directed SGI1 per admitted private generation (one when no mailbox).
 // No shared task state, scheduler or arbitrary IPI service.
 .Lap_before_timer:
    ldr x1,[x19,#{ap_low}]
    cbz x1,.Lap_timer
    ldr x3,[x19,#{handshake_high}]
    mov x1,xzr
    cmp x18,#2
    b.ne .Lap_publish_ipi_ready
    ldrb w1,[x21,#0x800]         // banked real GICv2 CPU target mask
    cbz w1,.Lap_bad_ipi
    sub w2,w1,#1
    tst w1,w2
    b.ne .Lap_bad_ipi
 .Lap_publish_ipi_ready:
    stlr x1,[x3]
    ldr x2,[x19,#{cookie}]
    add x4,x3,#8
    stlr x2,[x4]
    dc cvac,x3
    dc cvac,x4
    dsb sy
 .Lap_ipi_wait:
    mrs x28,CNTFRQ_EL0
    cbz x28,.Lap_bad_ipi
    mrs x27,CNTVCT_EL0
    ldr x13,[x19,#{ipi_wait_ticks}]
    cbz x13,.Lap_bad_ipi
    mov x1,#5
    mul x1,x28,x1
    cmp x13,x1
    b.hi .Lap_bad_ipi
    mov x15,#0x1000000
    ldr x0,[x19,#{async_mode}]
    cbz x0,.Lap_ipi_poll
    mov x0,#1
    bl .Lap_async_wait
    cmp x0,#1
    b.eq .Lap_async_ipi_done
    cbz x0,.Lap_ipi_timeout
    b .Lap_bad_ipi
 .Lap_async_ipi_done:
    str x29,[x19,#{ipi_token}]
    b .Lap_ipi_done
 .Lap_ipi_poll:
    cmp x18,#2
    b.ne .Lap_ipi_poll_v3
    ldr w29,[x22,#0xc]
    and w2,w29,#0x3ff
    b .Lap_ipi_id
 .Lap_ipi_poll_v3:
    mrs x29,ICC_IAR1_EL1
    and w2,w29,#0x00ffffff
 .Lap_ipi_id:
    cmp w2,#1020
    b.lo .Lap_ipi_ack
    cmp w2,#1023
    b.hi .Lap_ipi_ack
    mrs x1,CNTVCT_EL0
    sub x1,x1,x27
    cmp x1,x13
    b.hs .Lap_ipi_timeout
    yield
    subs x15,x15,#1
    b.ne .Lap_ipi_poll
    b .Lap_bad_ipi
 .Lap_ipi_ack:
    mov x17,#1
    str x29,[x19,#{ipi_token}]
    cmp w2,#1
    b.ne .Lap_bad_ipi
    cmp x18,#2
    b.ne .Lap_ipi_ack_v3
    ubfx w1,w29,#10,#3          // actual SGI sender CPU interface
    ldr x2,[x19,#{ipi_sender}]
    cmp x1,x2
    b.ne .Lap_bad_ipi
    str w29,[x22,#0x10]
    b .Lap_ipi_done
 .Lap_ipi_ack_v3:
    msr ICC_EOIR1_EL1,x29
    isb
 .Lap_ipi_done:
    dsb sy
    mov x17,xzr
    mrs x1,CNTVCT_EL0
    sub x1,x1,x27
    str x1,[x19,#{ipi_elapsed}]
    cbz x1,.Lap_bad_ipi
    // Mailbox mode is a bounded fixture, never an arbitrary command
    // execution facility. Each completed IAR/EOI path counts one IRQ.
    ldr x5,[x19,#{mb_rounds}]
    cbz x5,.Lap_timer
    cmp x5,#3
    b.hi .Lap_bad_ipi
    ldr x7,[x19,#{mb_irqs}]
    add x7,x7,#1
    str x7,[x19,#{mb_irqs}]
    ldr x3,[x19,#{handshake_high}]
    add x4,x3,#{mb_gen}
    ldar x6,[x4]               // generation publishes BSP command bytes
    ldr x0,[x19,#{rust_entry}]
    cbnz x0,.Lap_rust_compute  // actual bounded Rust validation path
    ldr x7,[x19,#{mb_done}]
    add x7,x7,#1
    cmp x6,x7
    b.ne .Lap_bad_generation   // replay, stale, skipped: no work/ACK
    cmp x6,x5
    b.hi .Lap_bad_generation
    ldr x7,[x3,#{mb_command}]
    ldr x9,[x19,#{cookie}]
    ror x8,x9,#51
    eor x8,x8,x6,ror #27
    cmp x7,x8
    b.ne .Lap_bad_generation   // another AP's cookie/payload forbidden
    ldr x0,[x19,#{probe_va}]
    cbz x0,.Lap_mailbox_reply
    bl .Lap_probe_step
    cbz x0,.Lap_bad_probe
    ldr x3,[x19,#{handshake_high}]
 .Lap_mailbox_reply:
    ror x8,x7,#11
    mvn x8,x8
    eor x8,x8,x9
    eor x8,x8,x6,ror #57      // reply deliberately depends on command
    ldr x9,[x19,#{mb_digest}]
    eor x9,x9,x8
    eor x9,x9,x7,ror #19
    str x9,[x19,#{mb_digest}]
    b .Lap_publish_mailbox
 // AAPCS64 call into only the separately RX-mapped Rust page. Save
 // private caller-saved state; callee may use all permitted scratch
 // registers but has no general kernel text, allocation or global data.
 .Lap_rust_compute:
    ldr x7,[x3,#{mb_command}]
    ldr x9,[x19,#{cookie}]
    sub sp,sp,#96
    stp x5,x6,[sp,#32]
    stp x7,x9,[sp,#48]
    stp x17,x18,[sp,#64]
    mov x0,x9                  // cookie
    ldr x1,[x19,#{mb_done}]     // completed generation
    mov x2,x6                  // acquired published generation
    mov x3,x7                  // command bytes
    ldr x4,[x19,#{mb_digest}]   // previous digest
    mov x5,sp                  // caller-owned fixed ComputeResult
    ldr x8,[x19,#{rust_entry}]
    blr x8                     // actual relocated no_std Rust leaf
    ldp x5,x6,[sp,#32]
    ldp x7,x9,[sp,#48]
    ldp x17,x18,[sp,#64]
    cmp x0,#1
    b.ne .Lap_rust_reject
    ldp x8,x10,[sp]            // only successful call initialized result
    ldr x12,[sp,#16]           // actual PC sampled inside Rust callee
    add sp,sp,#96
    str x12,[x19,#{rust_pc}]
    ldr x1,[x19,#{rust_calls}]
    add x1,x1,#1
    str x1,[x19,#{rust_calls}]
    stp x8,x10,[sp,#-16]!
    ldr x0,[x19,#{probe_va}]
    cbz x0,.Lap_rust_probe_done
    bl .Lap_probe_step
    cbz x0,.Lap_rust_probe_fail
 .Lap_rust_probe_done:
    ldp x8,x10,[sp],#16
    cmp x6,#2
    b.eq .Lap_child_pmm_maybe
    ldr x0,[x19,#{atomic_shared_va}]
    cbz x0,.Lap_rust_digest
    cmp x6,#1
    b.ne .Lap_rust_digest
    // Actual shared-page contention service only on generation 1.
    // The Rust leaf owns no arbitrary state or allocator; this caller
    // preserves its candidate mailbox result until it returns success.
    ldr x1,[x19,#{atomic_attempted}]
    cbnz x1,.Lap_bad_atomic
    mov x1,#1
    str x1,[x19,#{atomic_attempted}]
    sub sp,sp,#96
    stp x5,x6,[sp,#32]
    stp x7,x8,[sp,#48]
    stp x10,x18,[sp,#64]
    stp x17,x9,[sp,#80]
    ldr x1,[x19,#{atomic_index}]
    ldr x2,[x19,#{atomic_count}]
    mrs x3,CNTFRQ_EL0
    mov x4,sp                 // fixed 32-byte AP-owned result
    ldr x11,[x19,#{atomic_entry}]
    blr x11                   // actual Rust atomic CAS service
    ldp x5,x6,[sp,#32]
    ldp x7,x8,[sp,#48]
    ldp x10,x18,[sp,#64]
    ldp x17,x9,[sp,#80]
    cmp x0,#1
    b.ne .Lap_atomic_reject
    ldp x12,x13,[sp]          // actual ticket / stale expected loser
    ldp x14,x15,[sp,#16]      // CAS retries / real Rust callee PC
    add sp,sp,#96
    str x12,[x19,#{atomic_ticket}]
    str x13,[x19,#{atomic_stale}]
    str x14,[x19,#{atomic_retries}]
    str x15,[x19,#{atomic_pc}]
    mov x1,#1
    str x1,[x19,#{atomic_done}]
    b .Lap_rust_digest
 .Lap_atomic_reject:
    add sp,sp,#96
    b .Lap_bad_atomic
 .Lap_child_pmm_maybe:
    ldr x0,[x19,#{child_control_va}]
    cbz x0,.Lap_rust_digest
    ldr x1,[x19,#{child_attempted}]
    cbnz x1,.Lap_bad_child
    mov x1,#1
    str x1,[x19,#{child_attempted}]
    sub sp,sp,#96
    stp x5,x6,[sp,#32]
    stp x7,x8,[sp,#48]
    stp x10,x18,[sp,#64]
    stp x17,x9,[sp,#80]
    ldr x1,[x19,#{atomic_index}]
    ldr x2,[x19,#{atomic_count}]
    mrs x3,CNTFRQ_EL0
    add x3,x3,x3,lsl #1        // bounded 3-second child transaction/cleanup
    ldr x4,[x19,#{child_data_va}]
    mov x5,sp                  // fixed 32-byte AP result
    ldr x11,[x19,#{child_pmm_entry}]
    blr x11                    // actual bounded Rust PMM transaction
    ldp x5,x6,[sp,#32]
    ldp x7,x8,[sp,#48]
    ldp x10,x18,[sp,#64]
    ldp x17,x9,[sp,#80]
    cmp x0,#1
    b.ne .Lap_child_reject
    ldp x12,x13,[sp]            // actual physical frame, real sentinel
    ldp x14,x15,[sp,#16]        // actual OOM flag, Rust callee PC
    add sp,sp,#96
    str x12,[x19,#{child_frame}]
    str x13,[x19,#{child_value}]
    str x14,[x19,#{child_oom}]
    str x15,[x19,#{child_pc}]
    mov x1,#1
    str x1,[x19,#{child_done}]
    b .Lap_rust_digest
 .Lap_child_reject:
    add sp,sp,#96
    b .Lap_bad_child
 .Lap_rust_digest:
    str x10,[x19,#{mb_digest}]
    ldr x3,[x19,#{handshake_high}]
    b .Lap_publish_mailbox
 .Lap_rust_probe_fail:
    add sp,sp,#16
    b .Lap_bad_probe
 .Lap_rust_reject:
    add sp,sp,#96
    ldr x1,[x19,#{rust_rejects}]
    add x1,x1,#1
    str x1,[x19,#{rust_rejects}]
    b .Lap_bad_generation
 .Lap_publish_mailbox:
    str x6,[x19,#{mb_done}]
    str x8,[x3,#{mb_reply}]
    add x4,x3,#{mb_ack}
    stlr x6,[x4]               // publish reply only after hardware EOI
    cmp x6,x5
    b.lo .Lap_ipi_wait
    b .Lap_timer

 // Optional private leaf: gen1 read old data and BREAK; gen2 must
 // actually fault after BSP broadcast TLBI, then MAKE exact new leaf;
 // gen3 reads actual new data after another broadcast. No local TLBI
 // or AP writes to any unrelated descriptor.
 .Lap_probe_step:
    ldr x10,[x19,#{probe_va}]
    ldr x11,[x19,#{probe_slot}]
    cbz x10,.Lap_probe_fail
    cbz x11,.Lap_probe_fail
    cmp x6,#1
    b.eq .Lap_probe_old
    cmp x6,#2
    b.eq .Lap_probe_absent
    cmp x6,#3
    b.ne .Lap_probe_fail
    ldr x12,[x19,#{probe_checks}]
    cmp x12,#3
    b.ne .Lap_probe_fail
    ldr x12,[x11]
    ldr x13,[x19,#{probe_new_desc}]
    cmp x12,x13
    b.ne .Lap_probe_fail
    ldr x13,[x19,#{probe_new_pa}]
    ldr x14,[x19,#{probe_new_value}]
    str x30,[sp,#-16]!
    bl .Lap_probe_read
    ldr x30,[sp],#16
    cbz x0,.Lap_probe_fail
    mov x12,#7
    str x12,[x19,#{probe_checks}]
    mov x0,#1
    ret
 .Lap_probe_old:
    ldr x12,[x19,#{probe_checks}]
    cbnz x12,.Lap_probe_fail
    ldr x12,[x11]
    ldr x13,[x19,#{probe_old_desc}]
    cmp x12,x13
    b.ne .Lap_probe_fail
    ldr x13,[x19,#{probe_old_pa}]
    ldr x14,[x19,#{probe_old_value}]
    str x30,[sp,#-16]!
    bl .Lap_probe_read
    ldr x30,[sp],#16
    cbz x0,.Lap_probe_fail
    str xzr,[x11]               // actual AP-owned break
    dsb sy
    mov x12,#1
    str x12,[x19,#{probe_checks}]
    mov x0,#1
    ret
 .Lap_probe_absent:
    ldr x12,[x19,#{probe_checks}]
    cmp x12,#1
    b.ne .Lap_probe_fail
    ldr x12,[x11]
    cbnz x12,.Lap_probe_fail
    ldr x12,[x19,#{probe_fault_stage}]
    cbnz x12,.Lap_probe_fail
    mov x12,#1
    str x12,[x19,#{probe_fault_stage}]
 .Lap_probe_fault_load:
    ldr x0,[x10]                // MUST be a real EL1 translation fault
 .Lap_probe_fault_after:
    ldr x12,[x19,#{probe_fault_stage}]
    cmp x12,#2
    b.ne .Lap_probe_fail        // stale actual access succeeded: fail
    ldr x12,[x19,#{probe_new_desc}]
    str x12,[x11]               // make only after genuine fault witness
    dsb sy
    isb
    mov x12,#3
    str x12,[x19,#{probe_checks}]
    mov x0,#1
    ret
 .Lap_probe_read:
    // Seed/witness actual data access, then verify exact PA and rights.
    ldr x0,[x10]
    cmp x0,x14
    b.ne .Lap_probe_fail
    at s1e1r,x10
    isb
    mrs x0,PAR_EL1
    tbnz x0,#0,.Lap_probe_fail
    and x0,x0,#0x0000fffffffff000
    cmp x0,x13
    b.ne .Lap_probe_fail
    at s1e1w,x10
    isb
    mrs x0,PAR_EL1
    tbz x0,#0,.Lap_probe_fail
    at s1e0r,x10
    isb
    mrs x0,PAR_EL1
    tbz x0,#0,.Lap_probe_fail
    mov x0,#1
    ret
 .Lap_probe_fail:
    mov x0,#0
    ret

 // Real one-shot virtual timer, acknowledged with DAIF.I still masked.
 // No shared vector or scheduler dispatch. The CPU interface itself must
 // return the actual firmware-described PPI token, and ISTATUS must assert.
 .Lap_timer:
    // Optional AP-private EL0 lifecycle. Entry and all its exception
    // vectors live in a separate EL1 RX high page; no BSP code or heap.
    ldr x1,[x19,#{el0_stub}]
    cbz x1,.Lap_timer_local
    at s1e1r,x1
    isb
    mrs x3,PAR_EL1
    tbnz x3,#0,.Lap_bad_el0
    and x3,x3,#0x0000fffffffff000
    ldr x2,[x19,#{el0_stub_phys}]
    cmp x3,x2
    b.ne .Lap_bad_el0
    at s1e1w,x1
    isb
    mrs x3,PAR_EL1
    tbz x3,#0,.Lap_bad_el0
    at s1e0r,x1
    isb
    mrs x3,PAR_EL1
    tbz x3,#0,.Lap_bad_el0
    mov x0,#0
    blr x1
    cbz x0,.Lap_bad_el0
    // Re-enter the same retained user root only after the actual first
    // kernel-root restoration. An unexpected SVC must return failure,
    // not dispatch, resume or mark the second EL0 attempt successful.
    ldr x1,[x19,#{el0_stub}]
    mov x0,#1
    blr x1
    cbnz x0,.Lap_bad_el0
    ldr x0,[x19,#{el0_reject_phase}]
    cmp x0,#2
    b.ne .Lap_bad_el0
    ldr x0,[x19,#{el0_reject_restored}]
    ldr x1,[x19,#{ap_low}]
    cmp x0,x1
    b.ne .Lap_bad_el0
 .Lap_timer_local:
    // Optional real lower-EL0 local timer IRQ qualification. Its high
    // vector and GICv2 alias stay available on the isolated user root.
    ldr x1,[x19,#{el0_timer_stub}]
    cbz x1,.Lap_timer_hardware
    at s1e1r,x1
    isb
    mrs x3,PAR_EL1
    tbnz x3,#0,.Lap_bad_el0_timer
    and x3,x3,#0x0000fffffffff000
    ldr x2,[x19,#{el0_timer_stub_phys}]
    cmp x3,x2
    b.ne .Lap_bad_el0_timer
    at s1e1w,x1
    isb
    mrs x3,PAR_EL1
    tbz x3,#0,.Lap_bad_el0_timer
    at s1e0r,x1
    isb
    mrs x3,PAR_EL1
    tbz x3,#0,.Lap_bad_el0_timer
    mov x0,#0
    blr x1
    cbz x0,.Lap_bad_el0_timer
    // Second entry is a real timer-deadline retirement, not a resumed
    // task. Zero is the expected terminal return only with the verified
    // timeout trial record and restored private AP kernel root.
    ldr x1,[x19,#{el0_timer_stub}]
    mov x0,#1
    blr x1
    cbnz x0,.Lap_bad_el0_timer
    ldr x0,[x19,#{el0_timer_timeout_result}]
    cmp x0,#2
    b.ne .Lap_bad_el0_timer
    ldr x0,[x19,#{el0_timer_timeout_restored}]
    ldr x1,[x19,#{ap_low}]
    cmp x0,x1
    b.ne .Lap_bad_el0_timer
 .Lap_timer_hardware:
    ldr x1,[x19,#{el0_alt_stub}]
    cbz x1,.Lap_timer_original
    at s1e1r,x1
    isb
    mrs x3,PAR_EL1
    tbnz x3,#0,.Lap_bad_el0_alt
    and x3,x3,#0x0000fffffffff000
    ldr x2,[x19,#{el0_alt_stub_phys}]
    cmp x3,x2
    b.ne .Lap_bad_el0_alt
    at s1e1w,x1
    isb
    mrs x3,PAR_EL1
    tbz x3,#0,.Lap_bad_el0_alt
    at s1e0r,x1
    isb
    mrs x3,PAR_EL1
    tbz x3,#0,.Lap_bad_el0_alt
    blr x1
    cbz x0,.Lap_bad_el0_alt
 .Lap_timer_original:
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
    ldr x0,[x19,#{async_mode}]
    cbz x0,.Lap_poll
    mov x13,x28
    mov x0,#2
    bl .Lap_async_wait
    cmp x0,#1
    b.ne .Lap_bad_timer
    str x29,[x19,#{token}]
    ldr x1,[x19,#{timer_ctl}]
    b .Lap_timer_ctl_check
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
 .Lap_timer_ctl_check:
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
 .Lap_bad_mmu:
    mov x16,#0x107
    b .Lap_cleanup
 .Lap_ipi_timeout:
    str x1,[x19,#{ipi_elapsed}]
    mov x16,#0x109
    b .Lap_cleanup
 .Lap_bad_el0_alt:
    mov x16,#0x111
    b .Lap_cleanup
 .Lap_bad_el0_timer:
    mov x16,#0x110
    b .Lap_cleanup
 .Lap_bad_el0:
    mov x16,#0x10f
    b .Lap_cleanup
 .Lap_bad_child:
    mov x16,#0x10e
    b .Lap_cleanup
 .Lap_bad_atomic:
    mov x16,#0x10d
    b .Lap_cleanup
 .Lap_bad_probe:
    mov x16,#0x10b
    b .Lap_cleanup
 .Lap_bad_generation:
    mov x16,#0x10a
    b .Lap_cleanup
 .Lap_bad_ipi:
    mov x16,#0x108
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
    ldr x1,[x19,#{ap_low}]
    cbz x1,.Lap_v3_timer_mask
    orr w1,w26,#2
    str w1,[x23,#0x180]
    str w1,[x23,#0x280]
    b .Lap_v3_mask_wait
 .Lap_v3_timer_mask:
    str w26,[x23,#0x180]
    str w26,[x23,#0x280]
 .Lap_v3_mask_wait:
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

 // Actual asynchronous AP IRQ wait: no IAR polling. Interrupts are
 // enabled only after a bounded private phase and canary setup. The
 // vector masks I in saved PSTATE before ERET, then the waiter checks
 // canaries/SP/TPIDR and either consumes one validated token or times out.
 .Lap_async_wait:
    str x0,[x19,#{async_phase}]
    str xzr,[x19,#{async_status}]
    mov x3,#0x1357
    mov x4,#0x2468
    mov x8,#0x369c
    mov x12,#0x58ab
    mov x16,#0x7e19
    mov x14,sp
    msr daifclr,#2
    isb
 .Lap_async_spin:
    ldr x1,[x19,#{async_status}]
    cbnz x1,.Lap_async_delivered
    mrs x1,CNTVCT_EL0
    sub x1,x1,x27
    cmp x1,x13
    b.hs .Lap_async_deadline
    yield
    subs x15,x15,#1
    b.ne .Lap_async_spin
    msr daifset,#2
    isb
    ldr x1,[x19,#{async_status}]
    cbnz x1,.Lap_async_delivered
    mov x0,#2
    ret
 .Lap_async_deadline:
    msr daifset,#2
    isb
    ldr x0,[x19,#{async_status}]
    cbnz x0,.Lap_async_delivered
    mrs x1,CNTVCT_EL0
    sub x1,x1,x27               // actual counter deadline, not loop count
    mov x0,#0
    ret
 .Lap_async_delivered:
    msr daifset,#2
    isb
    ldr x0,[x19,#{async_status}]
    cmp x0,#1
    b.ne .Lap_async_bad
    mov x0,#0x1357
    cmp x3,x0
    b.ne .Lap_async_bad
    mov x0,#0x2468
    cmp x4,x0
    b.ne .Lap_async_bad
    mov x0,#0x369c
    cmp x8,x0
    b.ne .Lap_async_bad
    mov x0,#0x58ab
    cmp x12,x0
    b.ne .Lap_async_bad
    mov x0,#0x7e19
    cmp x16,x0
    b.ne .Lap_async_bad
    mov x0,sp
    cmp x0,x14
    b.ne .Lap_async_bad
    mrs x0,TPIDR_EL1
    cmp x0,x19
    b.ne .Lap_async_bad
    mrs x0,DAIF
    tbz x0,#7,.Lap_async_bad
    ldr x0,[x19,#{async_regs}]
    add x0,x0,#1
    str x0,[x19,#{async_regs}]
    ldr x29,[x19,#{async_token}]
    mov x0,#1
    ret
 .Lap_async_bad:
    mov x0,#2
    ret

 // Only current-EL SPx IRQ vector enters here. No user trap, scheduler,
 // shared heap or external Rust code. Preserve complete GPR frame on the
 // AP-owned high stack, acknowledge exactly one real IRQ, and ERET.
 .Lap_async_irq:
    sub sp,sp,#256
    stp x0,x1,[sp,#0]
    stp x2,x3,[sp,#16]
    stp x4,x5,[sp,#32]
    stp x6,x7,[sp,#48]
    stp x8,x9,[sp,#64]
    stp x10,x11,[sp,#80]
    stp x12,x13,[sp,#96]
    stp x14,x15,[sp,#112]
    stp x16,x17,[sp,#128]
    stp x18,x19,[sp,#144]
    stp x20,x21,[sp,#160]
    stp x22,x23,[sp,#176]
    stp x24,x25,[sp,#192]
    stp x26,x27,[sp,#208]
    stp x28,x29,[sp,#224]
    str x30,[sp,#240]

    mrs x0,TPIDR_EL1
    cmp x0,x19
    b.ne .Lap_async_trap
    ldr x1,[x19,#{async_mode}]
    cmp x1,#1
    b.ne .Lap_async_trap
    mrs x0,SPSR_EL1
    and x1,x0,#0xf
    cmp x1,#5
    b.ne .Lap_async_trap
    tbnz x0,#7,.Lap_async_trap   // actual pre-exception I unmasked
    str x0,[x19,#{async_spsr}]
    mov x0,sp
    ldr x1,[x19,#{stack_high_top}]
    sub x1,x1,#256
    cmp x0,x1
    b.ne .Lap_async_trap
    str x0,[x19,#{async_sp}]
    str x19,[x19,#{async_tpidr}]
    ldr x0,[x19,#{async_phase}]
    cmp x0,#1
    b.eq .Lap_async_read
    cmp x0,#2
    b.ne .Lap_async_trap
 .Lap_async_read:
    cmp x18,#2
    b.ne .Lap_async_read_v3
    ldr w29,[x22,#0xc]
    and w2,w29,#0x3ff
    b .Lap_async_id
 .Lap_async_read_v3:
    cmp x18,#3
    b.ne .Lap_async_trap
    mrs x29,ICC_IAR1_EL1
    and w2,w29,#0x00ffffff
 .Lap_async_id:
    mov x3,#2                  // default invalid delivery
    cmp w2,#1020
    b.lo .Lap_async_real
    cmp w2,#1023
    b.ls .Lap_async_return     // spurious: never EOI
 .Lap_async_real:
    str x29,[x19,#{async_token}]
    ldr x1,[x19,#{async_count}]
    add x1,x1,#1
    str x1,[x19,#{async_count}]
    ldr x0,[x19,#{async_phase}]
    cmp x0,#1
    b.ne .Lap_async_timer_id
    cmp w2,#1
    b.ne .Lap_async_unexpected_token
    cmp x18,#2
    b.ne .Lap_async_valid
    ubfx w1,w29,#10,#3
    ldr x0,[x19,#{ipi_sender}]
    cmp x1,x0
    b.ne .Lap_async_unexpected_token
    b .Lap_async_valid
 .Lap_async_timer_id:
    cmp w2,w20
    b.ne .Lap_async_unexpected_token
    mrs x1,CNTV_CTL_EL0
    str x1,[x19,#{timer_ctl}]
    mov x0,#5
    and x1,x1,x0
    cmp x1,#5
    b.ne .Lap_async_unexpected_token
    msr CNTV_CTL_EL0,xzr        // stop actual level timer before EOI
    dsb sy
    isb
 .Lap_async_valid:
    mov x3,#1
    b .Lap_async_eoi
 .Lap_async_unexpected_token:
    msr CNTV_CTL_EL0,xzr
    dsb sy
 .Lap_async_eoi:
    cmp x18,#2
    b.ne .Lap_async_eoi_v3
    str w29,[x22,#0x10]
    b .Lap_async_return
 .Lap_async_eoi_v3:
    msr ICC_EOIR1_EL1,x29
    isb
 .Lap_async_return:
    dsb sy
    str x3,[x19,#{async_status}]
    mrs x0,SPSR_EL1
    orr x0,x0,#0x80            // return masked; exactly one delivery
    msr SPSR_EL1,x0
    ldp x0,x1,[sp,#0]
    ldp x2,x3,[sp,#16]
    ldp x4,x5,[sp,#32]
    ldp x6,x7,[sp,#48]
    ldp x8,x9,[sp,#64]
    ldp x10,x11,[sp,#80]
    ldp x12,x13,[sp,#96]
    ldp x14,x15,[sp,#112]
    ldp x16,x17,[sp,#128]
    ldp x18,x19,[sp,#144]
    ldp x20,x21,[sp,#160]
    ldp x22,x23,[sp,#176]
    ldp x24,x25,[sp,#192]
    ldp x26,x27,[sp,#208]
    ldp x28,x29,[sp,#224]
    ldr x30,[sp,#240]
    add sp,sp,#256
    eret

 .Lap_async_trap:
    msr daifset,#0xf
    mov x16,#0x10c
    b .Lap_poweroff

 // A physical exception must never enter the BSP vector/allocator. Record
 // actual syndrome and stop attempting the faulting device/register access.
 .Lap_trap:
    msr daifset,#0xf
    // Only the exact private faulting LDR may resume. No generic abort
    // recovery or protection bypass, and no register/state from EL0.
    ldr x0,[x19,#{probe_fault_stage}]
    cmp x0,#1
    b.ne .Lap_unexpected_trap
    mrs x0,ELR_EL1
    adr x1,.Lap_probe_fault_load
    cmp x0,x1
    b.ne .Lap_unexpected_trap
    mrs x0,SPSR_EL1
    and x0,x0,#0xf
    cmp x0,#5                  // EL1h
    b.ne .Lap_unexpected_trap
    mrs x0,ESR_EL1
    ubfx x1,x0,#26,#6
    cmp x1,#0x25               // current EL data abort
    b.ne .Lap_unexpected_trap
    and x1,x0,#0x3c
    cmp x1,#4                  // translation fault level 0..3
    b.ne .Lap_unexpected_trap
    tbnz x0,#6,.Lap_unexpected_trap
    tbnz x0,#10,.Lap_unexpected_trap
    mrs x1,FAR_EL1
    ldr x2,[x19,#{probe_va}]
    cmp x1,x2
    b.ne .Lap_unexpected_trap
    str x0,[x19,#{probe_fault_esr}]
    str x1,[x19,#{probe_fault_far}]
    mov x0,#2
    str x0,[x19,#{probe_fault_stage}]
    adr x0,.Lap_probe_fault_after
    msr ELR_EL1,x0
    eret
 .Lap_unexpected_trap:
    mrs x1,ESR_EL1
    str x1,[x19,#{esr}]
    mrs x1,FAR_EL1
    str x1,[x19,#{far}]
    mov x16,#0x105
    b .Lap_poweroff
 .Lap_poweroff:
    ldr x1,[x19,#{ap_low}]
    cbz x1,.Lap_poweroff_record
    mrs x1,SCTLR_EL1
    tbz x1,#0,.Lap_poweroff_record
    // Clean the active high aliases before switching to identity aliases.
    // Every context/stack/handshake page remains AP-owned until OFF.
    tbz x19,#63,.Lap_to_phys
    mrs x1,CTR_EL0
    ubfx x1,x1,#16,#4
    mov x2,#4
    lsl x14,x2,x1
    mov x10,x19
    bl .Lap_clean_page
    ldr x10,[x19,#{stack_high_top}]
    sub x10,x10,#1,lsl#12
    bl .Lap_clean_page
    ldr x10,[x19,#{handshake_high}]
    bl .Lap_clean_page
    // Local control alias may contain dirty table-line stores. Clean
    // to PoC while translation is still enabled, before CPU_OFF.
    ldr x10,[x19,#{probe_slot}]
    cbz x10,.Lap_no_probe_clean
    and x10,x10,#0xfffffffffffff000
    bl .Lap_clean_page
 .Lap_no_probe_clean:
    // The group page may still be used by other APs. Clean this AP's
    // coherent shared alias to PoC, never invalidate live peer lines.
    ldr x10,[x19,#{atomic_shared_va}]
    cbz x10,.Lap_no_atomic_clean
    add x11,x10,#1,lsl#12
 .Lap_atomic_clean:
    dc cvac,x10
    add x10,x10,x14
    cmp x10,x11
    b.lo .Lap_atomic_clean
 .Lap_no_atomic_clean:
    // Coherent real child PMM control page may still be read/written
    // by other PEs. Clean this AP's alias, never invalidate live peers.
    ldr x10,[x19,#{child_control_va}]
    cbz x10,.Lap_no_child_clean
    add x11,x10,#1,lsl#12
 .Lap_child_clean:
    dc cvac,x10
    add x10,x10,x14
    cmp x10,x11
    b.lo .Lap_child_clean
 .Lap_no_child_clean:
    dsb sy
 .Lap_to_phys:
    adr x9,.Lap_off_phys
    tbz x9,#63,.Lap_off_phys
    ldr x10,[x19,#{code_high}]
    sub x9,x9,x10
    ldr x10,[x19,#{code_phys}]
    add x9,x9,x10
    br x9
 .Lap_off_phys:
    ldr x19,[x19,#{arena_phys}]
    ldr x1,[x19,#{stack_top}]
    mov sp,x1
    msr TPIDR_EL1,x19
    adr x9,.Lap_vectors
    msr VBAR_EL1,x9
    isb
    mrs x1,CTR_EL0
    ubfx x1,x1,#16,#4
    mov x2,#4
    lsl x14,x2,x1
    mov x10,x19
    bl .Lap_clean_page
    add x10,x19,#1,lsl#12
    bl .Lap_clean_page
    add x10,x19,#2,lsl#12
    bl .Lap_clean_page
    dsb sy
    mrs x1,SCTLR_EL1
    bic x1,x1,#1
    bic x1,x1,#4
    bic x1,x1,#0x1000
    msr SCTLR_EL1,x1
    isb
    tlbi vmalle1
    dsb sy
    isb
    mrs x1,SCTLR_EL1
    str x1,[x19,#{after_ap_sctlr}]
    b .Lap_poweroff_record
 .Lap_clean_page:
    add x11,x10,#1,lsl#12
 .Lap_clean_line:
    dc civac,x10
    add x10,x10,x14
    cmp x10,x11
    b.lo .Lap_clean_line
    ret
 .Lap_poweroff_record:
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
    .rept 5
        b .Lap_trap
        .space 124
    .endr
    b .Lap_async_irq            // current EL with SPx, actual IRQ
    .space 124
    .rept 10
        b .Lap_trap
        .space 124
    .endr
    .global green_tea_arm_secondary_end
 green_tea_arm_secondary_end:
 "#,
 magic=const offset_of!(Context,magic),target=const offset_of!(Context,target),stack_top=const offset_of!(Context,stack_top),conduit=const offset_of!(Context,conduit),kind=const offset_of!(Context,kind),dist=const offset_of!(Context,dist),local=const offset_of!(Context,local),timer=const offset_of!(Context,timer),cookie=const offset_of!(Context,cookie),state=const offset_of!(Context,state),obs_aff=const offset_of!(Context,observed_affinity),obs_sp=const offset_of!(Context,observed_sp),obs_tpidr=const offset_of!(Context,observed_tpidr),obs_el=const offset_of!(Context,observed_el),obs_sctlr=const offset_of!(Context,observed_sctlr),enabled_before=const offset_of!(Context,enabled_before),enabled_after=const offset_of!(Context,enabled_after),token=const offset_of!(Context,token),elapsed=const offset_of!(Context,elapsed),timer_ctl=const offset_of!(Context,timer_ctl),ret_cookie=const offset_of!(Context,returned_cookie),esr=const offset_of!(Context,esr),far=const offset_of!(Context,far),off_result=const offset_of!(Context,off_result),
 ap_low=const offset_of!(Context,ap_low),ap_high=const offset_of!(Context,ap_high),ap_tcr=const offset_of!(Context,ap_tcr),ap_mair=const offset_of!(Context,ap_mair),code_phys=const offset_of!(Context,code_phys),code_high=const offset_of!(Context,code_high),arena_phys=const offset_of!(Context,arena_phys),ctx_high=const offset_of!(Context,ctx_high),stack_high_top=const offset_of!(Context,stack_high_top),guard_high=const offset_of!(Context,guard_high),handshake_high=const offset_of!(Context,handshake_high),ipi_sender=const offset_of!(Context,ipi_sender),obs_low=const offset_of!(Context,observed_low),obs_high=const offset_of!(Context,observed_high),obs_tcr=const offset_of!(Context,observed_tcr),obs_mair=const offset_of!(Context,observed_mair),obs_ap_sctlr=const offset_of!(Context,observed_ap_sctlr),obs_high_pc=const offset_of!(Context,observed_high_pc),obs_high_sp=const offset_of!(Context,observed_high_sp),obs_high_tpidr=const offset_of!(Context,observed_high_tpidr),ap_checks=const offset_of!(Context,ap_checks),ipi_token=const offset_of!(Context,ipi_token),ipi_elapsed=const offset_of!(Context,ipi_elapsed),ipi_wait_ticks=const offset_of!(Context,ipi_wait_ticks),after_ap_sctlr=const offset_of!(Context,after_ap_sctlr),
 mb_rounds=const offset_of!(Context,mailbox_rounds),mb_done=const offset_of!(Context,mailbox_completed),mb_irqs=const offset_of!(Context,mailbox_irqs),mb_digest=const offset_of!(Context,mailbox_digest),
 mb_command=const offset_of!(Handshake,command),mb_gen=const offset_of!(Handshake,generation),mb_reply=const offset_of!(Handshake,reply),mb_ack=const offset_of!(Handshake,ack),
 probe_va=const offset_of!(Context,probe_va),probe_slot=const offset_of!(Context,probe_slot),probe_old_pa=const offset_of!(Context,probe_old_pa),probe_new_pa=const offset_of!(Context,probe_new_pa),probe_old_desc=const offset_of!(Context,probe_old_desc),probe_new_desc=const offset_of!(Context,probe_new_desc),probe_old_value=const offset_of!(Context,probe_old_value),probe_new_value=const offset_of!(Context,probe_new_value),probe_checks=const offset_of!(Context,probe_checks),probe_fault_stage=const offset_of!(Context,probe_fault_stage),probe_fault_esr=const offset_of!(Context,probe_fault_esr),probe_fault_far=const offset_of!(Context,probe_fault_far),
 async_mode=const offset_of!(Context,async_irq_mode),async_phase=const offset_of!(Context,async_irq_phase),async_status=const offset_of!(Context,async_irq_status),async_token=const offset_of!(Context,async_irq_token),async_count=const offset_of!(Context,async_irq_count),async_regs=const offset_of!(Context,async_irq_regs_verified),async_spsr=const offset_of!(Context,async_irq_spsr),async_sp=const offset_of!(Context,async_irq_sp),async_tpidr=const offset_of!(Context,async_irq_tpidr),
 rust_entry=const offset_of!(Context,rust_compute_entry),rust_phys=const offset_of!(Context,rust_compute_phys),rust_checks=const offset_of!(Context,rust_entry_checks),rust_calls=const offset_of!(Context,rust_calls),rust_rejects=const offset_of!(Context,rust_rejects),rust_pc=const offset_of!(Context,rust_observed_pc),
 atomic_entry=const offset_of!(Context,atomic_entry),atomic_shared_va=const offset_of!(Context,atomic_shared_va),atomic_shared_phys=const offset_of!(Context,atomic_shared_phys),atomic_index=const offset_of!(Context,atomic_index),atomic_count=const offset_of!(Context,atomic_count),atomic_checks=const offset_of!(Context,atomic_checks),atomic_attempted=const offset_of!(Context,atomic_attempted),atomic_done=const offset_of!(Context,atomic_done),atomic_ticket=const offset_of!(Context,atomic_ticket),atomic_stale=const offset_of!(Context,atomic_stale),atomic_retries=const offset_of!(Context,atomic_retries),atomic_pc=const offset_of!(Context,atomic_pc),
 child_pmm_entry=const offset_of!(Context,child_pmm_entry),child_control_va=const offset_of!(Context,child_control_va),child_control_phys=const offset_of!(Context,child_control_phys),child_data_va=const offset_of!(Context,child_data_va),child_data_phys=const offset_of!(Context,child_data_phys),child_checks=const offset_of!(Context,child_checks),child_attempted=const offset_of!(Context,child_attempted),child_done=const offset_of!(Context,child_done),child_frame=const offset_of!(Context,child_frame),child_value=const offset_of!(Context,child_value),child_oom=const offset_of!(Context,child_oom),child_pc=const offset_of!(Context,child_pc),
 el0_stub=const offset_of!(Context,el0_stub),el0_stub_phys=const offset_of!(Context,el0_stub_phys),el0_reject_phase=const offset_of!(Context,el0_reject_phase),el0_reject_restored=const offset_of!(Context,el0_reject_restored),
 el0_timer_stub=const offset_of!(Context,el0_timer)+offset_of!(El0TimerContext,stub),el0_timer_stub_phys=const offset_of!(Context,el0_timer)+offset_of!(El0TimerContext,stub_phys),el0_timer_timeout_result=const offset_of!(Context,el0_timer)+offset_of!(El0TimerContext,timeout)+offset_of!(El0TimerTrial,result),el0_timer_timeout_restored=const offset_of!(Context,el0_timer)+offset_of!(El0TimerContext,timeout)+offset_of!(El0TimerTrial,restored),
 el0_alt_stub=const offset_of!(Context,el0_alt)+offset_of!(El0AltContext,stub),el0_alt_stub_phys=const offset_of!(Context,el0_alt)+offset_of!(El0AltContext,stub_phys)
);
