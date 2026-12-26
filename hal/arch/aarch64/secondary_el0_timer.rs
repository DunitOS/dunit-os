//! Private AP lower-EL timer-vector qualification. Same owned user root
//! as secondary_el0; additional immutable fixture in the owned RX page,
//! separate high-only EL1 vector and a GICv2 CPU-interface alias. This
//! is not a general process scheduler, AP syscall service or shared heap.
use super::{Context, El0TimerContext, El0TimerTrial, Entry, EntryType};
use super::super::{mmu::{translate,translated,Probe},user_space::USER_START};
use crate::boot_frames::PAGE_SIZE;
use core::{arch::global_asm, mem::offset_of, ptr, slice};

pub(super) const STUB_HIGH:usize=0xffff_8000_000b_0000;
pub(super) const GIC_HIGH:usize=0xffff_8000_000c_0000;
pub(super) const USER_OFFSET:usize=0x100;
extern "C" {
    static green_tea_arm_ap_timer_stub:u8;
    static green_tea_arm_ap_timer_end:u8;
    static green_tea_arm_ap_timer_user_start:u8;
    static green_tea_arm_ap_timer_user_after_svc:u8;
    static green_tea_arm_ap_timer_user_timeout:u8;
    static green_tea_arm_ap_timer_user_end:u8;
}
#[derive(Clone,Copy)]
pub(super) struct Image {
    pub(super) stub_phys:usize,
    pub(super) bytes:&'static [u8],
    entry:usize,
    after_svc:usize,
    timeout:usize,
}
impl Image {
    pub(super) fn populate(self,c:&mut Context) {
        c.el0_timer.stub=STUB_HIGH as u64;
        c.el0_timer.stub_phys=self.stub_phys as u64;
        c.el0_timer.gic_high=if c.kind==2 {GIC_HIGH as u64}else{0};
        c.el0_timer.entry=self.entry as u64;
        c.el0_timer.svc_after=self.after_svc as u64;
        c.el0_timer.timeout_entry=self.timeout as u64;
    }
}
pub(super) fn image()->Option<Image> {
    let va=ptr::addr_of!(green_tea_arm_ap_timer_stub) as usize;
    let end=ptr::addr_of!(green_tea_arm_ap_timer_end) as usize;
    if va%PAGE_SIZE!=0 || end.checked_sub(va)?!=PAGE_SIZE {return None;}
    let phys=translate(va,Probe::El1Read)?;
    if phys%PAGE_SIZE!=0 || !translated(va,phys,PAGE_SIZE,Probe::El1Read) || translate(va,Probe::El1Write).is_some() || translate(va,Probe::El0Read).is_some(){return None;}
    let start=ptr::addr_of!(green_tea_arm_ap_timer_user_start) as usize;
    let len=(ptr::addr_of!(green_tea_arm_ap_timer_user_end) as usize).checked_sub(start)?;
    if len==0 || len>128{return None;}
    let entry=USER_START+USER_OFFSET;
    let after=(ptr::addr_of!(green_tea_arm_ap_timer_user_after_svc) as usize).checked_sub(start)?;
    let timeout=(ptr::addr_of!(green_tea_arm_ap_timer_user_timeout) as usize).checked_sub(start)?;
    if after!=12 || timeout!=16 || len!=20 {return None;}
    Some(Image{stub_phys:phys,bytes:unsafe{slice::from_raw_parts(start as *const u8,len)},entry,after_svc:entry+after,timeout:entry+timeout})
}
pub(super) fn validate_image(entries:&[&Entry])->Option<()> {
    let phys=image()?.stub_phys;let end=phys.checked_add(PAGE_SIZE)?;
    entries.iter().any(|e|e.entry_type==EntryType::EXECUTABLE_AND_MODULES && e.base<=phys as u64 && e.base.checked_add(e.length).is_some_and(|last|last>=end as u64)).then_some(())
}
fn trial(c:&Context,t:&El0TimerTrial,mode:bool)->bool {
    let token=t.token & if c.kind==2 {0x3ff}else{0x00ff_ffff};
    t.selected==c.el0_root && t.restored==c.ap_low && t.irq_count==1
        && t.regs==31 && t.sp==c.el0_stack_top && t.spsr&0x3ff==0x340
        && t.ctl&5==5 && token==c.timer && t.deadline!=0 && t.arrival>=t.deadline
        && if mode {t.elr==c.el0_timer.timeout_entry && t.result==2}
           else {(t.elr==c.el0_timer.entry || t.elr==c.el0_timer.entry+4) && t.result==1}
}
pub(super) fn valid(c:&Context)->bool {
    trial(c,&c.el0_timer.normal,false) && trial(c,&c.el0_timer.timeout,true)
        && c.el0_timer.svc_esr==0x5600_0002 && c.el0_timer.svc_elr==c.el0_timer.svc_after
        && c.el0_timer.svc_sp==c.el0_stack_top && c.el0_timer.svc_regs==31
        && c.el0_timer.failure_esr==0 && c.el0_timer.failure_far==0 && c.el0_timer.stack_flag==1
}

// Normal controlled loop sees a private physical stack flag set by the
// actual timer IRQ. No syscall dispatch: the internal terminal SVC #2
// proves reg preservation and return after the real IRQ. Timeout loop
// never resumes after the second real virtual timer IRQ.
global_asm!(r#"
    .pushsection .rodata.arm_secondary_timer_user_fixture,"a"
    .balign 4
    .global green_tea_arm_ap_timer_user_start
 green_tea_arm_ap_timer_user_start:
    ldur x0,[sp,#-32]
    cbz x0,green_tea_arm_ap_timer_user_start
    svc #2
    .global green_tea_arm_ap_timer_user_after_svc
 green_tea_arm_ap_timer_user_after_svc:
    brk #0
    .global green_tea_arm_ap_timer_user_timeout
 green_tea_arm_ap_timer_user_timeout:
    b green_tea_arm_ap_timer_user_timeout
    .global green_tea_arm_ap_timer_user_end
 green_tea_arm_ap_timer_user_end:
    .popsection
"#);

global_asm!(r#"
    .section .arm_secondary_el0_timer,"ax"
    .balign 4096
    .global green_tea_arm_ap_timer_stub
 green_tea_arm_ap_timer_stub:
    stp x16,x17,[sp,#-128]!
    stp x18,x19,[sp,#16]
    stp x20,x21,[sp,#32]
    stp x22,x23,[sp,#48]
    stp x24,x25,[sp,#64]
    stp x26,x27,[sp,#80]
    stp x28,x29,[sp,#96]
    str x30,[sp,#112]
    msr daifset,#0xf
    mrs x19,TPIDR_EL1
    add x20,x19,#{ctx}
    cmp x0,#1
    b.hi .Ltimer_park
    str x0,[x20,#{mode}]
    add x21,x20,#{normal}
    cbz x0,.Ltimer_trial
    add x21,x20,#{timeout}
 .Ltimer_trial:
    mov x10,sp
    str x10,[x20,#{saved_sp}]
    mrs x10,VBAR_EL1
    str x10,[x20,#{saved_vbar}]
    mrs x10,TTBR0_EL1
    ldr x11,[x19,#{kernel_root}]
    cmp x10,x11
    b.ne .Ltimer_park
    ldr x11,[x19,#{user_root}]
    cbz x11,.Ltimer_fail
    cmp x10,x11
    b.eq .Ltimer_fail
    adr x10,.Ltimer_vectors
    msr VBAR_EL1,x10
    isb
    dsb sy
    msr TTBR0_EL1,x11
    isb
    tlbi vmalle1
    dsb sy
    isb
    ic iallu
    dsb sy
    isb
    mrs x10,TTBR0_EL1
    cmp x10,x11
    b.ne .Ltimer_fail
    str x10,[x21,#{selected}]
    ldr x10,[x20,#{entry}]
    at s1e0r,x10
    isb
    mrs x11,PAR_EL1
    tbnz x11,#0,.Ltimer_fail
    and x11,x11,#0x0000fffffffff000
    ldr x12,[x19,#{code_phys}]
    cmp x11,x12
    b.ne .Ltimer_fail
    at s1e0w,x10
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Ltimer_fail
    ldr x10,[x19,#{stack_alias}]
    at s1e1w,x10
    isb
    mrs x11,PAR_EL1
    tbnz x11,#0,.Ltimer_fail
    and x11,x11,#0x0000fffffffff000
    ldr x12,[x19,#{stack_phys}]
    cmp x11,x12
    b.ne .Ltimer_fail
    at s1e0r,x10
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Ltimer_fail
    ldr x11,[x19,#{kind}]
    cmp x11,#2
    b.ne .Ltimer_gic3_check
    ldr x10,[x20,#{gic_high}]
    cbz x10,.Ltimer_fail
    at s1e1w,x10
    isb
    mrs x11,PAR_EL1
    tbnz x11,#0,.Ltimer_fail
    and x11,x11,#0x0000fffffffff000
    ldr x12,[x19,#{local}]
    cmp x11,x12
    b.ne .Ltimer_fail
    at s1e0r,x10
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Ltimer_fail
    b .Ltimer_device_ready
 .Ltimer_gic3_check:
    cmp x11,#3
    b.ne .Ltimer_fail
    ldr x10,[x20,#{gic_high}]
    cbnz x10,.Ltimer_fail
 .Ltimer_device_ready:
    // Neither low device VA nor high kernel context is user-accessible.
    ldr x10,[x19,#{local}]
    at s1e1r,x10
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Ltimer_fail
    at s1e0r,x19
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Ltimer_fail
    ldr x10,[x19,#{stack_alias}]
    add x10,x10,#1,lsl#12
    ldr x11,[x20,#{mode}]
    cbnz x11,.Ltimer_second
    stur xzr,[x10,#-32]
    ldr x10,[x20,#{entry}]
    b .Ltimer_user_entry
 .Ltimer_second:
    ldur x11,[x10,#-32]
    cmp x11,#1
    b.ne .Ltimer_fail
    ldr x10,[x20,#{timeout_entry}]
 .Ltimer_user_entry:
    msr ELR_EL1,x10
    ldr x10,[x19,#{top}]
    msr SP_EL0,x10
    // Actual EL0t IRQ unmasked; D/A/F remain masked. No arbitrary
    // application execution: private fixed loop and one-shot watchdog.
    mov x10,#0x340
    msr SPSR_EL1,x10
    mrs x10,CNTV_CTL_EL0
    tbnz x10,#0,.Ltimer_fail
    mrs x10,CNTFRQ_EL0
    mov x11,#50
    udiv x10,x10,x11
    cbz x10,.Ltimer_fail
    mrs x11,CNTVCT_EL0
    adds x10,x10,x11
    b.cs .Ltimer_fail
    str x10,[x21,#{deadline}]
    msr CNTV_CVAL_EL0,x10
    mov x10,#1
    msr CNTV_CTL_EL0,x10
    isb
    mov x0,xzr
    .irp reg,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30
        mov x\reg,#(0x100+\reg)
    .endr
    eret

    .macro save_user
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
    .endm
 .Ltimer_irq:
    save_user
    mov x22,#1                 // actual lower AArch64 IRQ vector
    b .Ltimer_trap
 .Ltimer_sync:
    save_user
    mov x22,#2                 // actual lower AArch64 sync vector
 .Ltimer_trap:
    mrs x19,TPIDR_EL1
    add x20,x19,#{ctx}
    ldr x10,[x20,#{mode}]
    add x21,x20,#{normal}
    cbz x10,.Ltimer_trap_mode
    add x21,x20,#{timeout}
 .Ltimer_trap_mode:
    mrs x15,SPSR_EL1
    and x10,x15,#0x3ff
    cmp x10,#0x340
    b.ne .Ltimer_bad_vector
    mrs x10,TTBR0_EL1
    ldr x11,[x19,#{user_root}]
    cmp x10,x11
    b.ne .Ltimer_bad_vector
    mrs x14,SP_EL0
    ldr x10,[x19,#{top}]
    cmp x14,x10
    b.ne .Ltimer_bad_vector
    mrs x13,ELR_EL1
    cmp x22,#1
    b.eq .Ltimer_irq_check
    ldr x10,[x20,#{mode}]
    cbnz x10,.Ltimer_bad_vector
    ldr x10,[x21,#{irq_count}]
    cmp x10,#1
    b.ne .Ltimer_bad_vector
    mrs x12,ESR_EL1
    movz x10,#0x5600,lsl#16
    movk x10,#2
    cmp x12,x10
    b.ne .Ltimer_bad_vector
    ldr x10,[x20,#{svc_after}]
    cmp x13,x10
    b.ne .Ltimer_bad_vector
    mov x10,#1                 // the actual user flag load completed
    b .Ltimer_reg_check
 .Ltimer_irq_check:
    ldr x10,[x21,#{irq_count}]
    cbnz x10,.Ltimer_bad_vector
    ldr x10,[x20,#{mode}]
    cbnz x10,.Ltimer_irq_timeout_pc
    ldr x10,[x20,#{entry}]
    cmp x13,x10
    b.eq .Ltimer_irq_pc_ok
    add x10,x10,#4
    cmp x13,x10
    b.ne .Ltimer_bad_vector
    b .Ltimer_irq_pc_ok
 .Ltimer_irq_timeout_pc:
    ldr x10,[x20,#{timeout_entry}]
    cmp x13,x10
    b.ne .Ltimer_bad_vector
 .Ltimer_irq_pc_ok:
    mov x10,xzr                // x0 was zero; other 30 are distinct
 .Ltimer_reg_check:
    ldr x11,[sp,#0]
    cmp x11,x10
    b.ne .Ltimer_bad_vector
    mov x10,#1
 .Ltimer_regs:
    ldr x11,[sp,x10,lsl#3]
    add x12,x10,#0x100
    cmp x11,x12
    b.ne .Ltimer_bad_vector
    add x10,x10,#1
    cmp x10,#31
    b.lo .Ltimer_regs
    cmp x22,#1
    b.eq .Ltimer_ack
    // Normal completion after an actual resume. The architectural
    // lower SVC response did not touch any of the restored GPRs or SP.
    mrs x10,ESR_EL1
    str x10,[x20,#{svc_esr}]
    str x13,[x20,#{svc_elr}]
    str x14,[x20,#{svc_sp}]
    mov x10,#31
    str x10,[x20,#{svc_regs}]
    mov x10,#1
    str x10,[x21,#{result}]
    b .Ltimer_leave
 .Ltimer_ack:
    str x15,[x21,#{spsr}]
    str x13,[x21,#{elr}]
    str x14,[x21,#{sp}]
    mov x10,#31
    str x10,[x21,#{regs}]
    ldr x10,[x19,#{kind}]
    cmp x10,#2
    b.ne .Ltimer_ack_v3
    ldr x10,[x20,#{gic_high}]
    ldr w11,[x10,#0xc]         // actual local GICC_IAR (high Device alias)
    and x12,x11,#0x3ff
    b .Ltimer_ack_token
 .Ltimer_ack_v3:
    cmp x10,#3
    b.ne .Ltimer_bad_vector
    mrs x11,ICC_IAR1_EL1
    and x12,x11,#0x00ffffff
 .Ltimer_ack_token:
    str x11,[x21,#{token}]
    mrs x13,CNTV_CTL_EL0
    str x13,[x21,#{ctl}]
    mrs x14,CNTVCT_EL0
    str x14,[x21,#{arrival}]
    msr CNTV_CTL_EL0,xzr        // stop actual level timer before EOI
    dsb sy
    isb
    cmp x12,#1020
    b.hs .Ltimer_bad_vector
    ldr x10,[x19,#{kind}]
    cmp x10,#2
    b.ne .Ltimer_eoi_v3
    ldr x10,[x20,#{gic_high}]
    str w11,[x10,#0x10]
    b .Ltimer_eoi_done
 .Ltimer_eoi_v3:
    msr ICC_EOIR1_EL1,x11
    isb
 .Ltimer_eoi_done:
    dsb sy
    ldr x10,[x19,#{timer}]
    cmp x12,x10
    b.ne .Ltimer_bad_vector
    mov x10,#5
    and x13,x13,x10
    cmp x13,#5
    b.ne .Ltimer_bad_vector
    ldr x10,[x21,#{deadline}]
    cmp x14,x10
    b.lo .Ltimer_bad_vector
    mov x10,#1
    str x10,[x21,#{irq_count}]
    ldr x10,[x20,#{mode}]
    cbnz x10,.Ltimer_timed_out
    // Signal only the already-owned fixture stack flag. Restore ALL
    // saved 31 GPRs and the same user ELR/SP without altering them.
    ldr x10,[x19,#{stack_alias}]
    add x10,x10,#1,lsl#12
    mov x11,#1
    stur x11,[x10,#-32]
    dsb sy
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
 .Ltimer_timed_out:
    // Real watchdog delivery from the controlled infinite user loop.
    // Do NOT resume or claim task success: terminal private timeout.
    mov x10,#2
    str x10,[x21,#{result}]
    b .Ltimer_leave
 .Ltimer_bad_vector:
    msr daifset,#0xf
    mrs x19,TPIDR_EL1
    add x20,x19,#{ctx}
    ldr x10,[x20,#{mode}]
    add x21,x20,#{normal}
    cbz x10,.Ltimer_bad_mode
    add x21,x20,#{timeout}
 .Ltimer_bad_mode:
    mrs x10,ESR_EL1
    str x10,[x20,#{failure_esr}]
    mrs x10,FAR_EL1
    str x10,[x20,#{failure_far}]
 .Ltimer_fail:
    str xzr,[x21,#{result}]
 .Ltimer_leave:
    msr daifset,#0xf
    msr CNTV_CTL_EL0,xzr
    dsb sy
    isb
    ldr x10,[x19,#{stack_alias}]
    mrs x11,CTR_EL0
    ubfx x11,x11,#16,#4
    mov x12,#4
    lsl x11,x12,x11
    cmp x11,#4096
    b.hi .Ltimer_park
    add x12,x10,#1,lsl#12
 .Ltimer_clean:
    dc cvac,x10
    add x10,x10,x11
    cmp x10,x12
    b.lo .Ltimer_clean
    dsb sy
    ldr x10,[x19,#{kernel_root}]
    cbz x10,.Ltimer_park
    msr TTBR0_EL1,x10
    isb
    tlbi vmalle1
    dsb sy
    isb
    mrs x11,TTBR0_EL1
    cmp x10,x11
    b.ne .Ltimer_park
    str x11,[x21,#{restored}]
    ldr x10,[x20,#{saved_vbar}]
    msr VBAR_EL1,x10
    isb
    msr SP_EL0,xzr
    ldr x10,[x20,#{saved_sp}]
    mov sp,x10
    ldr x0,[x21,#{result}]
    cmp x0,#1
    cset x0,eq                 // terminal timeout returns zero
    adr x10,.Ltimer_restore_kernel
    msr ELR_EL1,x10
    mov x10,#0x3c5
    msr SPSR_EL1,x10
    eret
 .Ltimer_restore_kernel:
    ldp x18,x19,[sp,#16]
    ldp x20,x21,[sp,#32]
    ldp x22,x23,[sp,#48]
    ldp x24,x25,[sp,#64]
    ldp x26,x27,[sp,#80]
    ldp x28,x29,[sp,#96]
    ldr x30,[sp,#112]
    ldp x16,x17,[sp],#128
    ret
 .Ltimer_park:
    msr daifset,#0xf
    wfe
    b .Ltimer_park
    .balign 2048
 .Ltimer_vectors:
    .rept 8
        b .Ltimer_bad_vector
        .space 124
    .endr
    b .Ltimer_sync
    .space 124
    b .Ltimer_irq
    .space 124
    .rept 6
        b .Ltimer_bad_vector
        .space 124
    .endr
    .global green_tea_arm_ap_timer_end
 green_tea_arm_ap_timer_end:
"#,
 ctx=const offset_of!(Context,el0_timer),kernel_root=const offset_of!(Context,ap_low),user_root=const offset_of!(Context,el0_root),code_phys=const offset_of!(Context,el0_code_phys),stack_alias=const offset_of!(Context,el0_stack_alias),stack_phys=const offset_of!(Context,el0_stack_phys),top=const offset_of!(Context,el0_stack_top),kind=const offset_of!(Context,kind),local=const offset_of!(Context,local),timer=const offset_of!(Context,timer),
 mode=const offset_of!(El0TimerContext,mode),normal=const offset_of!(El0TimerContext,normal),timeout=const offset_of!(El0TimerContext,timeout),saved_sp=const offset_of!(El0TimerContext,saved_sp),saved_vbar=const offset_of!(El0TimerContext,saved_vbar),entry=const offset_of!(El0TimerContext,entry),svc_after=const offset_of!(El0TimerContext,svc_after),timeout_entry=const offset_of!(El0TimerContext,timeout_entry),gic_high=const offset_of!(El0TimerContext,gic_high),svc_esr=const offset_of!(El0TimerContext,svc_esr),svc_elr=const offset_of!(El0TimerContext,svc_elr),svc_sp=const offset_of!(El0TimerContext,svc_sp),svc_regs=const offset_of!(El0TimerContext,svc_regs),failure_esr=const offset_of!(El0TimerContext,failure_esr),failure_far=const offset_of!(El0TimerContext,failure_far),
 selected=const offset_of!(El0TimerTrial,selected),restored=const offset_of!(El0TimerTrial,restored),deadline=const offset_of!(El0TimerTrial,deadline),arrival=const offset_of!(El0TimerTrial,arrival),token=const offset_of!(El0TimerTrial,token),ctl=const offset_of!(El0TimerTrial,ctl),spsr=const offset_of!(El0TimerTrial,spsr),elr=const offset_of!(El0TimerTrial,elr),sp=const offset_of!(El0TimerTrial,sp),irq_count=const offset_of!(El0TimerTrial,irq_count),regs=const offset_of!(El0TimerTrial,regs),result=const offset_of!(El0TimerTrial,result)
);
