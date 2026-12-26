//! Fixed private two-root AP alternation witness; real lower timers save
//! A then B and restore their retained architectural frames. No scheduler.
use super::{Context,El0AltContext,El0AltTask,El0TimerContext,Entry,EntryType};
use super::super::{mmu::{translate,translated,Probe},user_space::USER_START};
use crate::boot_frames::PAGE_SIZE;
use core::{arch::global_asm,mem::offset_of,ptr,slice};
pub(super) const STUB_HIGH:usize=0xffff_8000_000d_0000;
pub(super) const B_STACK_ALIAS:usize=0xffff_8000_000e_0000;
pub(super) const USER_OFFSET:usize=0x180;
extern "C" {
    static green_tea_arm_ap_alt_stub:u8;
    static green_tea_arm_ap_alt_end:u8;
    static green_tea_arm_ap_alt_user_start:u8;
    static green_tea_arm_ap_alt_user_loop:u8;
    static green_tea_arm_ap_alt_user_after_done:u8;
    static green_tea_arm_ap_alt_user_end:u8;
}
#[derive(Clone,Copy)]
pub(super) struct Image {
    pub(super) stub_phys:usize,
    pub(super) bytes:&'static [u8],
    entry:usize,loop_entry:usize,after_done:usize,
}
impl Image {
    pub(super) fn populate(self,c:&mut El0AltContext){
        c.stub=STUB_HIGH as u64;c.stub_phys=self.stub_phys as u64;
        c.entry=self.entry as u64;c.loop_entry=self.loop_entry as u64;c.after_done=self.after_done as u64;
    }
}
pub(super) fn image()->Option<Image>{
    let va=ptr::addr_of!(green_tea_arm_ap_alt_stub) as usize;
    let end=ptr::addr_of!(green_tea_arm_ap_alt_end) as usize;
    if va%PAGE_SIZE!=0 || end.checked_sub(va)?!=2*PAGE_SIZE{return None;}
    let phys=translate(va,Probe::El1Read)?;
    if phys%PAGE_SIZE!=0 || !translated(va,phys,2*PAGE_SIZE,Probe::El1Read){return None;}
    for i in 0..2 {let p=va+i*PAGE_SIZE;if translate(p,Probe::El1Write).is_some()||translate(p,Probe::El0Read).is_some(){return None;}}
    let start=ptr::addr_of!(green_tea_arm_ap_alt_user_start) as usize;
    let len=(ptr::addr_of!(green_tea_arm_ap_alt_user_end) as usize).checked_sub(start)?;
    let l=(ptr::addr_of!(green_tea_arm_ap_alt_user_loop) as usize).checked_sub(start)?;
    let d=(ptr::addr_of!(green_tea_arm_ap_alt_user_after_done) as usize).checked_sub(start)?;
    if (len,l,d)!=(24,8,20){return None;}
    let entry=USER_START+USER_OFFSET;
    Some(Image{stub_phys:phys,bytes:unsafe{slice::from_raw_parts(start as *const u8,len)},entry,loop_entry:entry+l,after_done:entry+d})
}
pub(super) fn validate_image(entries:&[&Entry])->Option<()> {
    let i=image()?;let end=i.stub_phys.checked_add(2*PAGE_SIZE)?;
    entries.iter().any(|e|e.entry_type==EntryType::EXECUTABLE_AND_MODULES&&e.base<=i.stub_phys as u64&&e.base.checked_add(e.length).is_some_and(|last|last>=end as u64)).then_some(())
}
fn task(c:&Context,t:&El0AltTask,id:(usize,usize,usize),canary:u64)->bool {
    let token=t.irq_token & if c.kind==2 {0x3ff}else{0x00ff_ffff};
    t.root as usize==id.0 && t.code_phys as usize==id.1 && t.stack_phys as usize==id.2 && t.canary==canary
        && t.selections==2 && t.restores==2 && t.ready==1 && t.saved==1 && t.resumed==1 && t.done==1
        && t.ready_esr==0x56000004 && t.ready_elr==c.el0_alt.loop_entry
        && token==c.timer && t.irq_ctl&5==5 && t.irq_deadline!=0 && t.irq_arrival>=t.irq_deadline
        && t.irq_regs==31 && t.irq_spsr&0x3ff==0x340 && t.irq_sp==c.el0_stack_top
        && (t.irq_elr==c.el0_alt.loop_entry || t.irq_elr==c.el0_alt.loop_entry+4)
        && t.frame_sp==t.irq_sp && t.frame_elr==t.irq_elr && t.frame_spsr==t.irq_spsr
        && t.regs[0]==0 && t.regs.iter().enumerate().skip(1).all(|(i,&r)|r==canary+i as u64)
        && t.done_esr==0x56000003 && t.done_elr==c.el0_alt.after_done && t.done_regs==31 && t.done_sp==c.el0_stack_top
        && t.stack_flag==1 && t.stack_sentinel==canary+1 && t.stack_brk==0xd420_0000 && t.stack_cookie==if canary==0x100 {c.cookie}else{0}
}
pub(super) fn valid(c:&Context,a:(usize,usize,usize),b:(usize,usize,usize))->bool {
    let q=&c.el0_alt;
    a.0!=b.0&&a.1!=b.1&&a.2!=b.2&&q.stage==4&&q.switches==4&&q.kernel_switches==4&&q.result==1
        && q.restored==c.ap_low&&q.failure_esr==0&&q.failure_far==0&&task(c,&q.a,a,0x100)&&task(c,&q.b,b,0x200)
}

global_asm!(r#"
    .pushsection .rodata.arm_secondary_alt_fixture,"a"
    .balign 4
    .global green_tea_arm_ap_alt_user_start
 green_tea_arm_ap_alt_user_start:
    stur x1,[sp,#-48]
    svc #4
    .global green_tea_arm_ap_alt_user_loop
 green_tea_arm_ap_alt_user_loop:
    ldur x0,[sp,#-32]
    cbz x0,green_tea_arm_ap_alt_user_loop
    svc #3
    .global green_tea_arm_ap_alt_user_after_done
 green_tea_arm_ap_alt_user_after_done:
    brk #0
    .global green_tea_arm_ap_alt_user_end
 green_tea_arm_ap_alt_user_end:
    .popsection
"#);

global_asm!(r#"
    .section .arm_secondary_el0_alt,"ax"
    .balign 4096
    .global green_tea_arm_ap_alt_stub
 green_tea_arm_ap_alt_stub:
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
    mov x10,sp
    str x10,[x20,#{saved_sp}]
    mrs x10,VBAR_EL1
    str x10,[x20,#{saved_vbar}]
    mrs x10,TTBR0_EL1
    ldr x11,[x19,#{kernel_root}]
    cmp x10,x11
    b.ne .Lalt_park
    // Verify actual second high RX vector page before VBAR.
    adr x10,.Lalt_vectors
    at s1e1r,x10
    isb
    mrs x11,PAR_EL1
    tbnz x11,#0,.Lalt_park
    and x11,x11,#0x0000fffffffff000
    ldr x12,[x20,#{stub_phys}]
    add x12,x12,#1,lsl#12
    cmp x11,x12
    b.ne .Lalt_park
    at s1e1w,x10
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Lalt_park
    at s1e0r,x10
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Lalt_park
    msr VBAR_EL1,x10
    isb
 .Lalt_select:
    // Each root switch passes through the independently owned AP kernel
    // TTBR0, never through an untrusted physical or virtual pointer.
    ldr x10,[x20,#{current}]
    cmp x10,#1
    b.hi .Lalt_park
    add x21,x20,#{a}
    cbz x10,.Lalt_task
    add x21,x20,#{b}
 .Lalt_task:
    mrs x10,TTBR0_EL1
    ldr x11,[x19,#{kernel_root}]
    cmp x10,x11
    b.ne .Lalt_park
    ldr x11,[x21,#{root}]
    cbz x11,.Lalt_fail
    cmp x10,x11
    b.eq .Lalt_fail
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
    b.ne .Lalt_fail
    ldr x10,[x21,#{selections}]
    add x10,x10,#1
    str x10,[x21,#{selections}]
    ldr x10,[x20,#{switches}]
    add x10,x10,#1
    str x10,[x20,#{switches}]
    ldr x10,[x20,#{entry}]
    at s1e0r,x10
    isb
    mrs x11,PAR_EL1
    tbnz x11,#0,.Lalt_fail
    and x11,x11,#0x0000fffffffff000
    ldr x12,[x21,#{code_phys}]
    cmp x11,x12
    b.ne .Lalt_fail
    at s1e0w,x10
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Lalt_fail
    ldr x10,[x19,#{top}]
    sub x10,x10,#8
    at s1e0w,x10
    isb
    mrs x11,PAR_EL1
    tbnz x11,#0,.Lalt_fail
    and x11,x11,#0x0000fffffffff000
    ldr x12,[x21,#{stack_phys}]
    cmp x11,x12
    b.ne .Lalt_fail
    ldr x10,[x19,#{guard}]
    at s1e0r,x10
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Lalt_fail
    ldr x10,[x21,#{stack_alias}]
    at s1e1w,x10
    isb
    mrs x11,PAR_EL1
    tbnz x11,#0,.Lalt_fail
    and x11,x11,#0x0000fffffffff000
    ldr x12,[x21,#{stack_phys}]
    cmp x11,x12
    b.ne .Lalt_fail
    at s1e0r,x10
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Lalt_fail
    ldr x10,[x19,#{local}]
    at s1e1r,x10
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Lalt_fail
    at s1e0r,x19
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Lalt_fail
    ldr x10,[x19,#{kind}]
    cmp x10,#2
    b.ne .Lalt_gic3
    ldr x10,[x19,#{gic_high}]
    cbz x10,.Lalt_fail
    at s1e1w,x10
    isb
    mrs x11,PAR_EL1
    tbnz x11,#0,.Lalt_fail
    and x11,x11,#0x0000fffffffff000
    ldr x12,[x19,#{local}]
    cmp x11,x12
    b.ne .Lalt_fail
    at s1e0r,x10
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Lalt_fail
    b .Lalt_ready_root
 .Lalt_gic3:
    cmp x10,#3
    b.ne .Lalt_fail
 .Lalt_ready_root:
    ldr x10,[x20,#{saved_sp}]
    mov sp,x10
    ldr x10,[x21,#{saved}]
    cbnz x10,.Lalt_resume_saved
    ldr x10,[x21,#{selections}]
    cmp x10,#1
    b.ne .Lalt_fail
    ldr x10,[x21,#{stack_alias}]
    add x10,x10,#1,lsl#12
    stur xzr,[x10,#-32]
    stur xzr,[x10,#-48]
    ldr x10,[x19,#{top}]
    msr SP_EL0,x10
    ldr x10,[x20,#{entry}]
    msr ELR_EL1,x10
    mov x10,#0x340
    msr SPSR_EL1,x10
    ldr x15,[x21,#{canary}]
    mov x0,xzr
    .irp reg,1,2,3,4,5,6,7,8,9,10,11,12,13,14,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30
        add x\reg,x15,#\reg
    .endr
    add x15,x15,#15
    eret
 .Lalt_resume_saved:
    ldr x10,[x21,#{selections}]
    cmp x10,#2
    b.ne .Lalt_fail
    ldr x10,[x21,#{resumed}]
    cbnz x10,.Lalt_fail
    ldr x10,[x21,#{frame_sp}]
    msr SP_EL0,x10
    ldr x10,[x21,#{frame_elr}]
    msr ELR_EL1,x10
    ldr x10,[x21,#{frame_spsr}]
    msr SPSR_EL1,x10
    mov x10,#1
    str x10,[x21,#{resumed}]
    // One-second real watchdog on broken resume, separate from first IRQ
    // deadline recorded in the retained task frame.
    mrs x10,CNTFRQ_EL0
    cbz x10,.Lalt_fail
    mrs x11,CNTVCT_EL0
    adds x10,x10,x11
    b.cs .Lalt_fail
    msr CNTV_CVAL_EL0,x10
    mov x10,#1
    msr CNTV_CTL_EL0,x10
    isb
    sub sp,sp,#256
    add x10,x21,#{regs}
    mov x11,xzr
 .Lalt_load_saved:
    ldr x12,[x10,x11,lsl#3]
    str x12,[sp,x11,lsl#3]
    add x11,x11,#1
    cmp x11,#31
    b.lo .Lalt_load_saved
    b .Lalt_restore_user

    .macro alt_save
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
 .Lalt_irq:
    alt_save
    mov x22,#1
    b .Lalt_trap
 .Lalt_sync:
    alt_save
    mov x22,#2
 .Lalt_trap:
    mrs x19,TPIDR_EL1
    add x20,x19,#{ctx}
    ldr x23,[x20,#{current}]
    add x21,x20,#{a}
    cbz x23,.Lalt_trap_task
    cmp x23,#1
    b.ne .Lalt_park
    add x21,x20,#{b}
 .Lalt_trap_task:
    mrs x15,SPSR_EL1
    and x10,x15,#0x3ff
    cmp x10,#0x340
    b.ne .Lalt_bad
    mrs x10,TTBR0_EL1
    ldr x11,[x21,#{root}]
    cmp x10,x11
    b.ne .Lalt_bad
    mrs x14,SP_EL0
    ldr x10,[x19,#{top}]
    cmp x14,x10
    b.ne .Lalt_bad
    mrs x13,ELR_EL1
    cmp x22,#1
    b.eq .Lalt_irq_origin
    mrs x10,ESR_EL1
    movz x11,#0x5600,lsl#16
    movk x11,#4
    cmp x10,x11
    b.eq .Lalt_ready_svc
    movk x11,#3
    cmp x10,x11
    b.ne .Lalt_bad
    ldr x10,[x20,#{after_done}]
    cmp x13,x10
    b.ne .Lalt_bad
    ldr x10,[x21,#{saved}]
    cmp x10,#1
    b.ne .Lalt_bad
    ldr x10,[x21,#{resumed}]
    cmp x10,#1
    b.ne .Lalt_bad
    ldr x10,[x20,#{stage}]
    add x11,x23,#2
    cmp x10,x11
    b.ne .Lalt_bad
    mov x22,#3
    mov x10,#1
    b .Lalt_check_regs
 .Lalt_ready_svc:
    ldr x10,[x21,#{ready}]
    cbnz x10,.Lalt_bad
    ldr x10,[x20,#{stage}]
    cmp x10,x23
    b.ne .Lalt_bad
    ldr x10,[x20,#{loop_entry}]
    cmp x13,x10
    b.ne .Lalt_bad
    mov x22,#2
    mov x10,xzr
    b .Lalt_check_regs
 .Lalt_irq_origin:
    ldr x10,[x21,#{ready}]
    cmp x10,#1
    b.ne .Lalt_bad
    ldr x10,[x21,#{saved}]
    cbnz x10,.Lalt_bad
    ldr x10,[x20,#{stage}]
    cmp x10,x23
    b.ne .Lalt_bad
    ldr x10,[x20,#{loop_entry}]
    cmp x13,x10
    b.eq .Lalt_irq_pc
    add x10,x10,#4
    cmp x13,x10
    b.ne .Lalt_bad
 .Lalt_irq_pc:
    mov x10,xzr
 .Lalt_check_regs:
    ldr x11,[sp,#0]
    cmp x10,x11
    b.ne .Lalt_bad
    ldr x16,[x21,#{canary}]
    mov x10,#1
 .Lalt_regs:
    ldr x11,[sp,x10,lsl#3]
    add x12,x16,x10
    cmp x11,x12
    b.ne .Lalt_bad
    add x10,x10,#1
    cmp x10,#31
    b.lo .Lalt_regs
    cmp x22,#1
    b.eq .Lalt_ack
    cmp x22,#3
    b.eq .Lalt_done
    // Actual readiness SVC after real user sentinel write. Arm timer
    // only here and resume exact unchanged readiness-SVC user frame.
    ldr x10,[x21,#{stack_alias}]
    add x10,x10,#1,lsl#12
    ldur x11,[x10,#-48]
    add x12,x16,#1
    cmp x11,x12
    b.ne .Lalt_bad
    ldur x11,[x10,#-32]
    cbnz x11,.Lalt_bad
    mrs x10,ESR_EL1
    str x10,[x21,#{ready_esr}]
    str x13,[x21,#{ready_elr}]
    mov x10,#1
    str x10,[x21,#{ready}]
    mrs x10,CNTFRQ_EL0
    mov x11,#50
    udiv x10,x10,x11
    cbz x10,.Lalt_bad
    mrs x11,CNTVCT_EL0
    adds x10,x10,x11
    b.cs .Lalt_bad
    str x10,[x21,#{irq_deadline}]
    msr CNTV_CVAL_EL0,x10
    mov x10,#1
    msr CNTV_CTL_EL0,x10
    isb
    b .Lalt_restore_user
 .Lalt_ack:
    str x13,[x21,#{irq_elr}]
    str x14,[x21,#{irq_sp}]
    str x15,[x21,#{irq_spsr}]
    mov x10,#31
    str x10,[x21,#{irq_regs}]
    ldr x10,[x19,#{kind}]
    cmp x10,#2
    b.ne .Lalt_ack_v3
    ldr x10,[x19,#{gic_high}]
    ldr w11,[x10,#0xc]
    and x12,x11,#0x3ff
    b .Lalt_ack_token
 .Lalt_ack_v3:
    cmp x10,#3
    b.ne .Lalt_bad
    mrs x11,ICC_IAR1_EL1
    and x12,x11,#0x00ffffff
 .Lalt_ack_token:
    str x11,[x21,#{irq_token}]
    mrs x13,CNTV_CTL_EL0
    str x13,[x21,#{irq_ctl}]
    mrs x14,CNTVCT_EL0
    str x14,[x21,#{irq_arrival}]
    msr CNTV_CTL_EL0,xzr
    dsb sy
    isb
    cmp x12,#1020
    b.hs .Lalt_bad
    ldr x10,[x19,#{kind}]
    cmp x10,#2
    b.ne .Lalt_eoi_v3
    ldr x10,[x19,#{gic_high}]
    str w11,[x10,#0x10]
    b .Lalt_eoi_done
 .Lalt_eoi_v3:
    msr ICC_EOIR1_EL1,x11
    isb
 .Lalt_eoi_done:
    dsb sy
    ldr x10,[x19,#{timer}]
    cmp x12,x10
    b.ne .Lalt_bad
    mov x10,#5
    and x13,x13,x10
    cmp x13,#5
    b.ne .Lalt_bad
    ldr x10,[x21,#{irq_deadline}]
    cmp x14,x10
    b.lo .Lalt_bad
    // Copy ACTUAL interrupted GPR frame into that task's retained high
    // owner, with architectural SP/ELR/SPSR, not a reconstruction.
    add x10,x21,#{regs}
    mov x11,xzr
 .Lalt_save_frame:
    ldr x12,[sp,x11,lsl#3]
    str x12,[x10,x11,lsl#3]
    add x11,x11,#1
    cmp x11,#31
    b.lo .Lalt_save_frame
    ldr x10,[x21,#{irq_sp}]
    str x10,[x21,#{frame_sp}]
    ldr x10,[x21,#{irq_elr}]
    str x10,[x21,#{frame_elr}]
    ldr x10,[x21,#{irq_spsr}]
    str x10,[x21,#{frame_spsr}]
    mov x10,#1
    str x10,[x21,#{saved}]
    ldr x10,[x21,#{stack_alias}]
    add x10,x10,#1,lsl#12
    mov x11,#1
    stur x11,[x10,#-32]
    dsb sy
    b .Lalt_switch_kernel
 .Lalt_done:
    // Actual terminal SVC after exact saved-frame ERET. Distinct flags
    // and sentinels must still be physically owned by this root.
    ldr x10,[x21,#{stack_alias}]
    add x10,x10,#1,lsl#12
    ldur x11,[x10,#-32]
    cmp x11,#1
    b.ne .Lalt_bad
    ldur x11,[x10,#-48]
    add x12,x16,#1
    cmp x11,x12
    b.ne .Lalt_bad
    mrs x10,ESR_EL1
    str x10,[x21,#{done_esr}]
    str x13,[x21,#{done_elr}]
    str x14,[x21,#{done_sp}]
    mov x10,#31
    str x10,[x21,#{done_regs}]
    mov x10,#1
    str x10,[x21,#{done}]
 .Lalt_switch_kernel:
    msr daifset,#0xf
    msr CNTV_CTL_EL0,xzr
    dsb sy
    isb
    ldr x10,[x19,#{kernel_root}]
    cbz x10,.Lalt_park
    msr TTBR0_EL1,x10
    isb
    tlbi vmalle1
    dsb sy
    isb
    mrs x11,TTBR0_EL1
    cmp x10,x11
    b.ne .Lalt_park
    ldr x10,[x21,#{restores}]
    add x10,x10,#1
    str x10,[x21,#{restores}]
    ldr x10,[x20,#{kernel_switches}]
    add x10,x10,#1
    str x10,[x20,#{kernel_switches}]
    ldr x10,[x20,#{stage}]
    add x10,x10,#1
    str x10,[x20,#{stage}]
    cmp x10,#4
    b.eq .Lalt_complete
    and x10,x10,#1
    str x10,[x20,#{current}]
    b .Lalt_select
 .Lalt_complete:
    mov x10,#1
    str x10,[x20,#{result}]
    b .Lalt_leave
 .Lalt_restore_user:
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
 .Lalt_bad:
    msr daifset,#0xf
    mrs x19,TPIDR_EL1
    add x20,x19,#{ctx}
    mrs x10,ESR_EL1
    str x10,[x20,#{failure_esr}]
    mrs x10,FAR_EL1
    str x10,[x20,#{failure_far}]
 .Lalt_fail:
    str xzr,[x20,#{result}]
 .Lalt_leave:
    msr daifset,#0xf
    msr CNTV_CTL_EL0,xzr
    dsb sy
    isb
    ldr x10,[x19,#{kernel_root}]
    cbz x10,.Lalt_park
    msr TTBR0_EL1,x10
    isb
    tlbi vmalle1
    dsb sy
    isb
    mrs x11,TTBR0_EL1
    cmp x10,x11
    b.ne .Lalt_park
    str x11,[x20,#{restored}]
    // BSP does not touch either exclusive physical stack until OFF.
    mrs x11,CTR_EL0
    ubfx x11,x11,#16,#4
    mov x12,#4
    lsl x11,x12,x11
    cmp x11,#4096
    b.hi .Lalt_park
    add x21,x20,#{a}
    ldr x10,[x21,#{stack_alias}]
    add x12,x10,#1,lsl#12
 .Lalt_clean_a:
    dc cvac,x10
    add x10,x10,x11
    cmp x10,x12
    b.lo .Lalt_clean_a
    add x21,x20,#{b}
    ldr x10,[x21,#{stack_alias}]
    add x12,x10,#1,lsl#12
 .Lalt_clean_b:
    dc cvac,x10
    add x10,x10,x11
    cmp x10,x12
    b.lo .Lalt_clean_b
    dsb sy
    ldr x10,[x20,#{saved_vbar}]
    msr VBAR_EL1,x10
    isb
    msr SP_EL0,xzr
    ldr x10,[x20,#{saved_sp}]
    mov sp,x10
    ldr x0,[x20,#{result}]
    adr x10,.Lalt_return
    msr ELR_EL1,x10
    mov x10,#0x3c5
    msr SPSR_EL1,x10
    eret
 .Lalt_return:
    ldp x18,x19,[sp,#16]
    ldp x20,x21,[sp,#32]
    ldp x22,x23,[sp,#48]
    ldp x24,x25,[sp,#64]
    ldp x26,x27,[sp,#80]
    ldp x28,x29,[sp,#96]
    ldr x30,[sp,#112]
    ldp x16,x17,[sp],#128
    ret
 .Lalt_park:
    msr daifset,#0xf
    wfe
    b .Lalt_park
    .balign 4096
 .Lalt_vectors:
    .rept 8
        b .Lalt_bad
        .space 124
    .endr
    b .Lalt_sync
    .space 124
    b .Lalt_irq
    .space 124
    .rept 6
        b .Lalt_bad
        .space 124
    .endr
    .balign 4096
    .global green_tea_arm_ap_alt_end
 green_tea_arm_ap_alt_end:
"#,
 ctx=const offset_of!(Context,el0_alt),kernel_root=const offset_of!(Context,ap_low),top=const offset_of!(Context,el0_stack_top),guard=const offset_of!(Context,el0_guard),kind=const offset_of!(Context,kind),local=const offset_of!(Context,local),timer=const offset_of!(Context,timer),gic_high=const offset_of!(Context,el0_timer)+offset_of!(El0TimerContext,gic_high),
 a=const offset_of!(El0AltContext,a),b=const offset_of!(El0AltContext,b),stub_phys=const offset_of!(El0AltContext,stub_phys),saved_sp=const offset_of!(El0AltContext,saved_sp),saved_vbar=const offset_of!(El0AltContext,saved_vbar),current=const offset_of!(El0AltContext,current),stage=const offset_of!(El0AltContext,stage),switches=const offset_of!(El0AltContext,switches),kernel_switches=const offset_of!(El0AltContext,kernel_switches),entry=const offset_of!(El0AltContext,entry),loop_entry=const offset_of!(El0AltContext,loop_entry),after_done=const offset_of!(El0AltContext,after_done),result=const offset_of!(El0AltContext,result),restored=const offset_of!(El0AltContext,restored),failure_esr=const offset_of!(El0AltContext,failure_esr),failure_far=const offset_of!(El0AltContext,failure_far),
 root=const offset_of!(El0AltTask,root),code_phys=const offset_of!(El0AltTask,code_phys),stack_phys=const offset_of!(El0AltTask,stack_phys),stack_alias=const offset_of!(El0AltTask,stack_alias),canary=const offset_of!(El0AltTask,canary),selections=const offset_of!(El0AltTask,selections),restores=const offset_of!(El0AltTask,restores),ready=const offset_of!(El0AltTask,ready),saved=const offset_of!(El0AltTask,saved),resumed=const offset_of!(El0AltTask,resumed),done=const offset_of!(El0AltTask,done),ready_esr=const offset_of!(El0AltTask,ready_esr),ready_elr=const offset_of!(El0AltTask,ready_elr),irq_deadline=const offset_of!(El0AltTask,irq_deadline),irq_arrival=const offset_of!(El0AltTask,irq_arrival),irq_token=const offset_of!(El0AltTask,irq_token),irq_ctl=const offset_of!(El0AltTask,irq_ctl),irq_regs=const offset_of!(El0AltTask,irq_regs),irq_spsr=const offset_of!(El0AltTask,irq_spsr),irq_elr=const offset_of!(El0AltTask,irq_elr),irq_sp=const offset_of!(El0AltTask,irq_sp),done_esr=const offset_of!(El0AltTask,done_esr),done_elr=const offset_of!(El0AltTask,done_elr),done_regs=const offset_of!(El0AltTask,done_regs),done_sp=const offset_of!(El0AltTask,done_sp),regs=const offset_of!(El0AltTask,regs),frame_sp=const offset_of!(El0AltTask,frame_sp),frame_elr=const offset_of!(El0AltTask,frame_elr),frame_spsr=const offset_of!(El0AltTask,frame_spsr)
);
