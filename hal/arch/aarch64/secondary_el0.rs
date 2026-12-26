//! Bounded private AP EL0 qualification.  Uses the actual shared user-space
//! mapper and owned PMM frames, a separate AP high vector page, and one
//! straight-line built-in fixture. No external process, scheduler, public
//! syscall dispatch, shared heap or arbitrary user execution on an AP.
use super::{cache_transfer, Context};
use super::super::{mmu::{translate, translated, Probe, UserAccess}, user_space::{UserAddressSpace, USER_START, STACK_START, GUARD_START}};
use crate::{boot_frames::PAGE_SIZE, pmm_pool::PhysicalMemoryManager};
use core::{arch::global_asm, mem::offset_of, ptr, slice};

pub(super) const STUB_HIGH: usize = 0xffff_8000_0009_0000;
pub(super) const STACK_ALIAS: usize = 0xffff_8000_000a_0000;
const TOP: usize = STACK_START + PAGE_SIZE;
const BRK: u64 = 0xd420_0000;
const PRIVATE_TRAP: u64 = 0x5a5;
extern "C" {
    static green_tea_arm_ap_el0_stub: u8;
    static green_tea_arm_ap_el0_end: u8;
    static green_tea_arm_ap_user_start: u8;
    static green_tea_arm_ap_user_after_svc: u8;
    static green_tea_arm_ap_user_guard_load: u8;
    static green_tea_arm_ap_user_code_write: u8;
    static green_tea_arm_ap_user_reject_entry: u8;
    static green_tea_arm_ap_user_end: u8;
}

pub(super) struct ApUserRoot<'p> {
    space: Option<UserAddressSpace<'p>>,
    hhdm: usize,
    stub_phys: usize,
    code_phys: usize,
    stack_phys: usize,
    after_svc: usize,
    guard_load: usize,
    code_write: usize,
    reject_entry:usize,
    remote: bool,
    stack_return: (u64, u64),
    #[cfg(feature = "arm-secondary-el0-timer-probe")]
    timer_image:super::secondary_el0_timer::Image,
    #[cfg(feature = "arm-secondary-el0-timer-probe")]
    timer_flag:u64,
    #[cfg(feature = "arm-secondary-el0-alt-probe")]
    alt_image:super::secondary_el0_alt::Image,
    #[cfg(feature = "arm-secondary-el0-alt-probe")]
    alt_sentinel:u64,
}
impl Drop for ApUserRoot<'_> {
    fn drop(&mut self) {
        if self.remote {
            // Never retire a root/frame while a submitted PE may still
            // use it. Uncertain PSCI completion deliberately retains it.
            if let Some(space) = self.space.take() { core::mem::forget(space); }
        }
    }
}
impl<'p> ApUserRoot<'p> {
    pub(super) fn prepare(pool: &'p PhysicalMemoryManager, hhdm: usize) -> Option<Self> {
        let stub = ptr::addr_of!(green_tea_arm_ap_el0_stub) as usize;
        let end = ptr::addr_of!(green_tea_arm_ap_el0_end) as usize;
        if stub % PAGE_SIZE != 0 || end.checked_sub(stub)? != PAGE_SIZE { return None; }
        let stub_phys = translate(stub, Probe::El1Read)?;
        if stub_phys % PAGE_SIZE != 0 || !translated(stub, stub_phys, PAGE_SIZE, Probe::El1Read) || translate(stub, Probe::El1Write).is_some() || translate(stub, Probe::El0Read).is_some() { return None; }
        let start = ptr::addr_of!(green_tea_arm_ap_user_start) as usize;
        let bytes = (ptr::addr_of!(green_tea_arm_ap_user_end) as usize).checked_sub(start)?;
        if bytes == 0 || bytes > PAGE_SIZE { return None; }
        let target = |addr: *const u8| {
            let off = (addr as usize).checked_sub(start)?;
            (off < bytes && off % 4 == 0).then(|| USER_START + off)
        };
        let after_svc = target(ptr::addr_of!(green_tea_arm_ap_user_after_svc))?;
        let guard_load = target(ptr::addr_of!(green_tea_arm_ap_user_guard_load))?;
        let code_write = target(ptr::addr_of!(green_tea_arm_ap_user_code_write))?;
        let reject_entry=target(ptr::addr_of!(green_tea_arm_ap_user_reject_entry))?;
        if !(USER_START < after_svc && after_svc < guard_load && guard_load < code_write && code_write<reject_entry) { return None; }
        // Same user leaf admission, checked region and W^X as the BSP
        // loader. Only one stack page is needed for this private fixture.
        let mut space = unsafe { UserAddressSpace::new(pool,hhdm)? };
        let user_bytes=unsafe {slice::from_raw_parts(start as *const u8,bytes)};
        #[cfg(not(feature = "arm-secondary-el0-timer-probe"))]
        space.map_region(USER_START..USER_START+PAGE_SIZE, UserAccess::ReadExecute, USER_START, user_bytes)?;
        #[cfg(feature = "arm-secondary-el0-alt-probe")]
        let alt_image=super::secondary_el0_alt::image()?;
        #[cfg(feature = "arm-secondary-el0-timer-probe")]
        let timer_image={
            // Same exclusively owned RX frame, fixed non-overlapping
            // offsets, no post-publication executable mutation.
            let image=super::secondary_el0_timer::image()?;
            let off=super::secondary_el0_timer::USER_OFFSET;
            let end=off.checked_add(image.bytes.len())?;
            let mut initial=[0u8;512];
            if bytes>off || end>initial.len(){return None;}
            initial[..bytes].copy_from_slice(user_bytes);
            initial[off..end].copy_from_slice(image.bytes);
            #[cfg(feature = "arm-secondary-el0-alt-probe")]
            let end={
                let a=super::secondary_el0_alt::USER_OFFSET;
                let b=a.checked_add(alt_image.bytes.len())?;
                if end>a||b>initial.len(){return None;}
                initial[a..b].copy_from_slice(alt_image.bytes);b
            };
            space.map_region(USER_START..USER_START+PAGE_SIZE,UserAccess::ReadExecute,USER_START,&initial[..end])?;
            image
        };
        space.map_region(STACK_START..TOP, UserAccess::ReadWrite, TOP-8, &BRK.to_le_bytes())?;
        let (code_phys, code_access) = space.page(USER_START)?;
        let (stack_phys, stack_access) = space.page(STACK_START)?;
        if code_phys == stack_phys || code_access != UserAccess::ReadExecute || stack_access != UserAccess::ReadWrite || space.page(GUARD_START).is_some() { return None; }
        space.clean_ap_fixture([USER_START,STACK_START], |va,n,clean| unsafe {cache_transfer(va,n,clean)})?;
        Some(Self {space:Some(space),hhdm,stub_phys,code_phys,stack_phys,after_svc,guard_load,code_write,reject_entry,remote:false,stack_return:(0,0),
            #[cfg(feature = "arm-secondary-el0-timer-probe")] timer_image,
            #[cfg(feature = "arm-secondary-el0-timer-probe")] timer_flag:0,
            #[cfg(feature = "arm-secondary-el0-alt-probe")] alt_image,
            #[cfg(feature = "arm-secondary-el0-alt-probe")] alt_sentinel:0
        })
    }
    pub(super) fn stub_phys(&self) -> usize { self.stub_phys }
    pub(super) fn stack_phys(&self) -> usize { self.stack_phys }
    #[cfg(feature = "arm-secondary-el0-timer-probe")]
    pub(super) fn timer_stub_phys(&self)->usize {self.timer_image.stub_phys}
    #[cfg(feature = "arm-secondary-el0-alt-probe")]
    pub(super) fn alt_stub_phys(&self)->usize {self.alt_image.stub_phys}
    #[cfg(feature = "arm-secondary-el0-alt-probe")]
    pub(super) fn populate_alt(&self,c:&mut super::El0AltContext,second:bool){
        if !second {self.alt_image.populate(c);}
        let t=if second {&mut c.b}else{&mut c.a};
        let id=self.identity();t.root=id.0 as u64;t.code_phys=id.1 as u64;t.stack_phys=id.2 as u64;
        t.stack_alias=if second {super::secondary_el0_alt::B_STACK_ALIAS as u64}else{STACK_ALIAS as u64};
        t.canary=if second {0x200}else{0x100};
    }
    pub(super) fn identity(&self) -> (usize,usize,usize) {
        (self.space.as_ref().expect("retained AP user owner").root(), self.code_phys,self.stack_phys)
    }
    pub(super) fn populate(&self,c:&mut Context) {
        c.el0_stub=STUB_HIGH as u64;
        c.el0_stub_phys=self.stub_phys as u64;
        c.el0_root=self.identity().0 as u64;
        c.el0_code_phys=self.code_phys as u64;
        c.el0_stack_phys=self.stack_phys as u64;
        c.el0_entry=USER_START as u64;
        c.el0_stack_top=TOP as u64;
        c.el0_stack_alias=STACK_ALIAS as u64;
        c.el0_guard=GUARD_START as u64;
        c.el0_after_svc=self.after_svc as u64;
        c.el0_guard_load=self.guard_load as u64;
        c.el0_code_write=self.code_write as u64;
        c.el0_reject_entry=self.reject_entry as u64;
        #[cfg(feature = "arm-secondary-el0-timer-probe")]
        self.timer_image.populate(c);
    }
    pub(super) fn submitted(&mut self) {self.remote=true;}
    pub(super) fn powered_off(&mut self) -> Option<()> {
        // The BSP only touches this alias again once authoritative OFF
        // was witnessed; the AP cleaned the stack through its high alias.
        unsafe { cache_transfer(self.hhdm.checked_add(self.stack_phys)?,PAGE_SIZE,false)?; }
        let mut bytes=[0u8;16];
        self.space.as_ref()?.copy_from_user(TOP-16,&mut bytes)?;
        self.stack_return=(u64::from_le_bytes(bytes[..8].try_into().ok()?),u64::from_le_bytes(bytes[8..].try_into().ok()?));
        #[cfg(feature = "arm-secondary-el0-timer-probe")]
        {
            let mut flag=[0u8;8];
            self.space.as_ref()?.copy_from_user(TOP-32,&mut flag)?;
            self.timer_flag=u64::from_le_bytes(flag);
        }
        #[cfg(feature = "arm-secondary-el0-alt-probe")]
        {
            let mut s=[0u8;8];self.space.as_ref()?.copy_from_user(TOP-48,&mut s)?;self.alt_sentinel=u64::from_le_bytes(s);
        }
        self.remote=false;
        Some(())
    }
    pub(super) fn retired_stack(&self)->(u64,u64) {self.stack_return}
    #[cfg(feature = "arm-secondary-el0-timer-probe")]
    pub(super) fn retired_timer_flag(&self)->u64 {self.timer_flag}
    #[cfg(feature = "arm-secondary-el0-alt-probe")]
    pub(super) fn retired_alt(&self)->(u64,u64,u64,u64) { (self.timer_flag,self.alt_sentinel,self.stack_return.0,self.stack_return.1) }
}

pub(super) fn validate_image(entries:&[&super::Entry])->Option<()> {
    let va=ptr::addr_of!(green_tea_arm_ap_el0_stub) as usize;
    let phys=translate(va, Probe::El1Read)?;
    let end=phys.checked_add(PAGE_SIZE)?;
    entries.iter().any(|e| e.entry_type==super::EntryType::EXECUTABLE_AND_MODULES && e.base<=phys as u64 && e.base.checked_add(e.length).is_some_and(|last|last>=end as u64)).then_some(())
}

/// Actual unpublished user-root PMM OOM after allocating the first RX page.
pub(super) fn prove_prepare_oom(pool:&PhysicalMemoryManager,hhdm:usize)->Option<()> {
    const CHILD:usize=5;
    let baseline=pool.available_memory();
    let arena=pool.alloc_contiguous(CHILD+1)?;
    let phys=arena.as_usize();
    let result=(|| {
        let va=hhdm.checked_add(phys)?;
        if !translated(va,phys,(CHILD+1)*PAGE_SIZE,Probe::El1Write){return None;}
        let bitmap=unsafe{slice::from_raw_parts_mut(va as *mut u8,1)};
        let child=PhysicalMemoryManager::new(phys+PAGE_SIZE,CHILD*PAGE_SIZE,bitmap);
        let unpublished=ApUserRoot::prepare(&child,hhdm);
        let refused=unpublished.is_none();drop(unpublished);
        (refused && child.available_memory()==CHILD*PAGE_SIZE).then_some(())
    })();
    pool.free_contiguous(arena,CHILD+1);
    result?;
    (pool.available_memory()==baseline).then_some(())
}

/// Real OOM after one complete unpublished user owner. The second
/// distinct root fails after a bounded prefix; both owners rollback.
#[cfg(feature = "arm-secondary-el0-alt-probe")]
pub(super) fn prove_alt_pair_oom(pool:&PhysicalMemoryManager,hhdm:usize)->Option<()> {
    const CHILD:usize=12;
    let baseline=pool.available_memory();let arena=pool.alloc_contiguous(CHILD+1)?;let phys=arena.as_usize();
    let result=(|| {
        let va=hhdm.checked_add(phys)?;
        if !translated(va,phys,(CHILD+1)*PAGE_SIZE,Probe::El1Write){return None;}
        let bitmap=unsafe{slice::from_raw_parts_mut(va as *mut u8,2)};
        let child=PhysicalMemoryManager::new(phys+PAGE_SIZE,CHILD*PAGE_SIZE,bitmap);
        let a=ApUserRoot::prepare(&child,hhdm)?;
        let b=ApUserRoot::prepare(&child,hhdm);let refused=b.is_none();drop(b);drop(a);
        (refused&&child.available_memory()==CHILD*PAGE_SIZE).then_some(())
    })();pool.free_contiguous(arena,CHILD+1);result?;(pool.available_memory()==baseline).then_some(())
}

pub(super) fn valid(c:&Context,cookie:u64,id:(usize,usize,usize)) -> bool {
    let esr=c.el0_svc_esr;
    let guard=c.el0_guard_esr;
    let write=c.el0_write_esr;
    let nx=c.el0_nx_esr;
    c.el0_phase==5 && c.el0_result==1 && c.el0_root as usize==id.0
        && c.el0_code_phys as usize==id.1 && c.el0_stack_phys as usize==id.2
        && c.el0_selected_root==c.el0_root && c.el0_restored_root==c.ap_low
        && c.el0_failure_esr==0 && c.el0_failure_far==0
        && c.el0_reject_phase==2 && c.el0_reject_esr==0x5600_0001
        && c.el0_reject_elr==c.el0_reject_entry+4
        && c.el0_reject_selected==c.el0_root && c.el0_reject_restored==c.ap_low
        && c.el0_stack_value==cookie && c.el0_stack_brk==BRK
        && esr>>26==0x15 && esr&0xffff==0 && c.el0_svc_elr==c.el0_after_svc
        && guard>>26==0x24 && guard&0x3c==4 && guard&(1<<6|1<<10)==0 && c.el0_guard_far==c.el0_guard
        && write>>26==0x24 && write&0x3c==12 && write&(1<<6)!=0 && write&(1<<10)==0 && c.el0_write_far==c.el0_entry
        && nx>>26==0x20 && nx&0x3c==12 && nx&(1<<10)==0 && c.el0_nx_far==c.el0_stack_top-8
}

// Deliberate internal fixture: no loops, no syscalls dispatched by the
// kernel, no external addresses. BRK is failure if resumed past an
// expected fault. This immutable data is copied into each owned RX page.
global_asm!(r#"
    .pushsection .rodata.arm_secondary_user_fixture,"a"
    .balign 4
    .global green_tea_arm_ap_user_start
 green_tea_arm_ap_user_start:
    str x0,[sp,#-16]!
    ldr x1,[sp]
    svc #0
    .global green_tea_arm_ap_user_after_svc
 green_tea_arm_ap_user_after_svc:
    eor x2,x1,#1
    cmp x0,x2
    b.ne .Luser_bad
    .global green_tea_arm_ap_user_guard_load
 green_tea_arm_ap_user_guard_load:
    ldr x5,[x3]
    brk #0
    .global green_tea_arm_ap_user_code_write
 green_tea_arm_ap_user_code_write:
    str x0,[x4]
 .Luser_bad:
    brk #0
    .global green_tea_arm_ap_user_reject_entry
 green_tea_arm_ap_user_reject_entry:
    svc #1                     // actual unexpected SVC immediate
    brk #0                     // incorrect resume must fail
    .global green_tea_arm_ap_user_end
 green_tea_arm_ap_user_end:
    .popsection
"#);

// High-only architectural entry and dedicated exception vector. Save the
// AP's complete persistent assembly register set across the EL0 run;
// never expose any kernel register or SP to the fixture. The real lower
// exception registers are checked before each controlled ERET, and no
// normal trap dispatch, interrupt, heap, or low MMIO runs on the user root.
global_asm!(r#"
    .section .arm_secondary_el0,"ax"
    .balign 4096
    .global green_tea_arm_ap_el0_stub
 green_tea_arm_ap_el0_stub:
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
    cmp x0,#1
    b.hi .Lel0_park
    str x0,[x19,#{mode}]
    mov x10,sp
    str x10,[x19,#{saved_sp}]
    mrs x10,VBAR_EL1
    str x10,[x19,#{saved_vbar}]
    mrs x10,TTBR0_EL1
    ldr x11,[x19,#{ap_low}]
    cmp x10,x11
    b.ne .Lel0_park
    ldr x11,[x19,#{root}]
    cbz x11,.Lel0_fail
    cmp x10,x11
    b.eq .Lel0_fail
    adr x10,.Lel0_vectors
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
    b.ne .Lel0_fail
    ldr x12,[x19,#{mode}]
    cbnz x12,.Lel0_selected_reject
    str x10,[x19,#{selected}]
    b .Lel0_selected_done
 .Lel0_selected_reject:
    str x10,[x19,#{reject_selected}]
 .Lel0_selected_done:
    // Real EL0 permissions and exact private backing PAs, no low MMIO
    // or kernel-context translation in the selected user root.
    ldr x10,[x19,#{entry}]
    at s1e0r,x10
    isb
    mrs x11,PAR_EL1
    tbnz x11,#0,.Lel0_fail
    and x11,x11,#0x0000fffffffff000
    ldr x12,[x19,#{code_phys}]
    cmp x11,x12
    b.ne .Lel0_fail
    at s1e0w,x10
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Lel0_fail
    ldr x10,[x19,#{top}]
    sub x10,x10,#8
    at s1e0w,x10
    isb
    mrs x11,PAR_EL1
    tbnz x11,#0,.Lel0_fail
    and x11,x11,#0x0000fffffffff000
    ldr x12,[x19,#{stack_phys}]
    cmp x11,x12
    b.ne .Lel0_fail
    ldr x10,[x19,#{guard}]
    at s1e0r,x10
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Lel0_fail
    ldr x10,[x19,#{dist}]
    at s1e1r,x10
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Lel0_fail
    at s1e0r,x19
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Lel0_fail
    ldr x10,[x19,#{stack_alias}]
    at s1e1w,x10
    isb
    mrs x11,PAR_EL1
    tbnz x11,#0,.Lel0_fail
    and x11,x11,#0x0000fffffffff000
    ldr x12,[x19,#{stack_phys}]
    cmp x11,x12
    b.ne .Lel0_fail
    at s1e0r,x10
    isb
    mrs x11,PAR_EL1
    tbz x11,#0,.Lel0_fail
    ldr x10,[x19,#{top}]
    msr SP_EL0,x10
    ldr x10,[x19,#{mode}]
    cbnz x10,.Lel0_enter_reject
    mov x10,#1
    str x10,[x19,#{phase}]
    ldr x10,[x19,#{entry}]
    b .Lel0_enter
 .Lel0_enter_reject:
    mov x10,#1
    str x10,[x19,#{reject_phase}]
    ldr x10,[x19,#{reject_entry}]
 .Lel0_enter:
    msr ELR_EL1,x10
    mov x10,#0x3c0             // EL0t, D/A/I/F masked
    msr SPSR_EL1,x10
    ldr x0,[x19,#{cookie}]
    ldr x3,[x19,#{guard}]
    ldr x4,[x19,#{entry}]
    mov x8,#{private_trap}
    mov x1,xzr
    mov x2,xzr
    mov x5,xzr
    mov x6,xzr
    mov x7,xzr
    mov x9,xzr
    mov x10,xzr
    mov x11,xzr
    mov x12,xzr
    mov x13,xzr
    mov x14,xzr
    mov x15,xzr
    mov x16,xzr
    mov x17,xzr
    mov x18,xzr
    mov x19,xzr
    mov x20,xzr
    mov x21,xzr
    mov x22,xzr
    mov x23,xzr
    mov x24,xzr
    mov x25,xzr
    mov x26,xzr
    mov x27,xzr
    mov x28,xzr
    mov x29,xzr
    mov x30,xzr
    eret

 .Lel0_sync:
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
    mrs x19,TPIDR_EL1
    mrs x10,SPSR_EL1
    and x10,x10,#0x3ff
    cmp x10,#0x3c0            // genuine lower AArch64 EL0t
    b.ne .Lel0_bad_vector
    mrs x10,TTBR0_EL1
    ldr x11,[x19,#{root}]
    cmp x10,x11
    b.ne .Lel0_bad_vector
    mrs x10,ESR_EL1
    ubfx x11,x10,#26,#6
    mrs x12,ELR_EL1
    mrs x13,FAR_EL1
    ldr x14,[x19,#{mode}]
    cbnz x14,.Lel0_reject_sync
    ldr x14,[x19,#{phase}]
    cmp x14,#1
    b.eq .Lel0_svc
    cmp x14,#2
    b.eq .Lel0_guard_fault
    cmp x14,#3
    b.eq .Lel0_write_fault
    cmp x14,#4
    b.eq .Lel0_nx_fault
    b .Lel0_bad_vector
 .Lel0_reject_sync:
    // Expected actual *rejection*, not a second accepted syscall. No
    // resume: verify the admission failure and follow normal fail return.
    ldr x14,[x19,#{reject_phase}]
    cmp x14,#1
    b.ne .Lel0_bad_vector
    cmp x11,#0x15
    b.ne .Lel0_bad_vector
    and x11,x10,#0xffff
    cmp x11,#1
    b.ne .Lel0_bad_vector
    ldr x11,[x19,#{reject_entry}]
    add x11,x11,#4
    cmp x12,x11
    b.ne .Lel0_bad_vector
    ldr x11,[sp,#64]
    cmp x11,#{private_trap}
    b.ne .Lel0_bad_vector
    ldr x11,[sp,#0]
    ldr x14,[x19,#{cookie}]
    cmp x11,x14
    b.ne .Lel0_bad_vector
    mrs x11,SP_EL0
    ldr x14,[x19,#{top}]
    cmp x11,x14
    b.ne .Lel0_bad_vector
    str x10,[x19,#{reject_esr}]
    str x12,[x19,#{reject_elr}]
    mov x14,#2
    str x14,[x19,#{reject_phase}]
    b .Lel0_fail
 .Lel0_svc:
    cmp x11,#0x15
    b.ne .Lel0_bad_vector
    tst x10,#0xffff
    b.ne .Lel0_bad_vector
    ldr x11,[x19,#{after_svc}]
    cmp x12,x11
    b.ne .Lel0_bad_vector
    ldr x11,[sp,#64]
    cmp x11,#{private_trap}
    b.ne .Lel0_bad_vector
    ldp x11,x14,[sp,#0]
    ldr x15,[x19,#{cookie}]
    cmp x11,x15
    b.ne .Lel0_bad_vector
    cmp x14,x15
    b.ne .Lel0_bad_vector
    mrs x11,SP_EL0
    ldr x14,[x19,#{top}]
    sub x14,x14,#16
    cmp x11,x14
    b.ne .Lel0_bad_vector
    str x10,[x19,#{svc_esr}]
    str x12,[x19,#{svc_elr}]
    mov x14,#2
    str x14,[x19,#{phase}]
    eor x15,x15,#1
    str x15,[sp,#0]           // private fixture response; no public ABI
    b .Lel0_resume
 .Lel0_guard_fault:
    cmp x11,#0x24             // lower data abort, read translation fault
    b.ne .Lel0_bad_vector
    and x11,x10,#0x3c
    cmp x11,#4
    b.ne .Lel0_bad_vector
    tbnz x10,#6,.Lel0_bad_vector
    tbnz x10,#10,.Lel0_bad_vector
    ldr x11,[x19,#{guard_load}]
    cmp x12,x11
    b.ne .Lel0_bad_vector
    ldr x11,[x19,#{guard}]
    cmp x13,x11
    b.ne .Lel0_bad_vector
    str x10,[x19,#{guard_esr}]
    str x13,[x19,#{guard_far}]
    mov x14,#3
    str x14,[x19,#{phase}]
    ldr x11,[x19,#{code_write}]
    msr ELR_EL1,x11
    b .Lel0_resume
 .Lel0_write_fault:
    cmp x11,#0x24             // lower data abort, RX page write denied
    b.ne .Lel0_bad_vector
    and x11,x10,#0x3c
    cmp x11,#12
    b.ne .Lel0_bad_vector
    tbz x10,#6,.Lel0_bad_vector
    tbnz x10,#10,.Lel0_bad_vector
    ldr x11,[x19,#{code_write}]
    cmp x12,x11
    b.ne .Lel0_bad_vector
    ldr x11,[x19,#{entry}]
    cmp x13,x11
    b.ne .Lel0_bad_vector
    str x10,[x19,#{write_esr}]
    str x13,[x19,#{write_far}]
    mov x14,#4
    str x14,[x19,#{phase}]
    ldr x11,[x19,#{top}]
    sub x11,x11,#8            // actual BRK instruction on RW/NX page
    msr ELR_EL1,x11
    b .Lel0_resume
 .Lel0_nx_fault:
    cmp x11,#0x20             // lower instruction abort, NX permission
    b.ne .Lel0_bad_vector
    and x11,x10,#0x3c
    cmp x11,#12
    b.ne .Lel0_bad_vector
    tbnz x10,#10,.Lel0_bad_vector
    ldr x11,[x19,#{top}]
    sub x11,x11,#8
    cmp x12,x11
    b.ne .Lel0_bad_vector
    cmp x13,x11
    b.ne .Lel0_bad_vector
    str x10,[x19,#{nx_esr}]
    str x13,[x19,#{nx_far}]
    mov x14,#5
    str x14,[x19,#{phase}]
    mov x14,#1
    str x14,[x19,#{result}]
    b .Lel0_leave
 .Lel0_resume:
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
 .Lel0_bad_vector:
    msr daifset,#0xf
    mrs x19,TPIDR_EL1
    ldr x10,[x19,#{mode}]
    cbnz x10,.Lel0_bad_reject
    mrs x10,ESR_EL1
    str x10,[x19,#{failure_esr}]
    mrs x10,FAR_EL1
    str x10,[x19,#{failure_far}]
    b .Lel0_fail
 .Lel0_bad_reject:
    mrs x10,ESR_EL1
    str x10,[x19,#{reject_esr}]
    mrs x10,ELR_EL1
    str x10,[x19,#{reject_elr}]
    mov x10,#0xff
    str x10,[x19,#{reject_phase}]
 .Lel0_fail:
    ldr x10,[x19,#{mode}]
    cbnz x10,.Lel0_leave
    str xzr,[x19,#{result}]
 .Lel0_leave:
    // Stack is cleaned using the high EL1-owned alias, not a dereference
    // of an untrusted user VA. Restore AP-private kernel TTBR0 and VBAR
    // before ever returning to any code that might use low GIC mappings.
    ldr x10,[x19,#{stack_alias}]
    mrs x11,CTR_EL0
    ubfx x11,x11,#16,#4
    mov x12,#4
    lsl x11,x12,x11
    cmp x11,#4096
    b.hi .Lel0_park
    add x12,x10,#1,lsl#12
 .Lel0_clean:
    dc cvac,x10
    add x10,x10,x11
    cmp x10,x12
    b.lo .Lel0_clean
    dsb sy
    ldr x10,[x19,#{ap_low}]
    cbz x10,.Lel0_park
    msr TTBR0_EL1,x10
    isb
    tlbi vmalle1
    dsb sy
    isb
    mrs x11,TTBR0_EL1
    cmp x10,x11
    b.ne .Lel0_park
    ldr x10,[x19,#{mode}]
    cbnz x10,.Lel0_restored_reject
    str x11,[x19,#{restored}]
    ldr x0,[x19,#{result}]
    b .Lel0_restored_done
 .Lel0_restored_reject:
    str x11,[x19,#{reject_restored}]
    mov x0,xzr                 // actual rejected admission
 .Lel0_restored_done:
    ldr x10,[x19,#{saved_vbar}]
    msr VBAR_EL1,x10
    isb
    msr SP_EL0,xzr
    ldr x10,[x19,#{saved_sp}]
    mov sp,x10
    adr x10,.Lel0_restore_kernel
    msr ELR_EL1,x10
    mov x10,#0x3c5            // return to AP's own EL1h stack
    msr SPSR_EL1,x10
    eret
 .Lel0_restore_kernel:
    ldp x18,x19,[sp,#16]
    ldp x20,x21,[sp,#32]
    ldp x22,x23,[sp,#48]
    ldp x24,x25,[sp,#64]
    ldp x26,x27,[sp,#80]
    ldp x28,x29,[sp,#96]
    ldr x30,[sp,#112]
    ldp x16,x17,[sp],#128
    ret
 .Lel0_park:
    msr daifset,#0xf
    wfe
    b .Lel0_park
    .balign 2048
 .Lel0_vectors:
    .rept 8
        b .Lel0_bad_vector
        .space 124
    .endr
    b .Lel0_sync               // lower AArch64 synchronous only
    .space 124
    .rept 7
        b .Lel0_bad_vector
        .space 124
    .endr
    .global green_tea_arm_ap_el0_end
 green_tea_arm_ap_el0_end:
"#,
 private_trap=const PRIVATE_TRAP,
 ap_low=const offset_of!(Context,ap_low),dist=const offset_of!(Context,dist),cookie=const offset_of!(Context,cookie),
 root=const offset_of!(Context,el0_root),entry=const offset_of!(Context,el0_entry),code_phys=const offset_of!(Context,el0_code_phys),stack_phys=const offset_of!(Context,el0_stack_phys),top=const offset_of!(Context,el0_stack_top),stack_alias=const offset_of!(Context,el0_stack_alias),guard=const offset_of!(Context,el0_guard),after_svc=const offset_of!(Context,el0_after_svc),guard_load=const offset_of!(Context,el0_guard_load),code_write=const offset_of!(Context,el0_code_write),saved_sp=const offset_of!(Context,el0_saved_sp),saved_vbar=const offset_of!(Context,el0_saved_vbar),phase=const offset_of!(Context,el0_phase),result=const offset_of!(Context,el0_result),selected=const offset_of!(Context,el0_selected_root),restored=const offset_of!(Context,el0_restored_root),svc_esr=const offset_of!(Context,el0_svc_esr),svc_elr=const offset_of!(Context,el0_svc_elr),guard_esr=const offset_of!(Context,el0_guard_esr),guard_far=const offset_of!(Context,el0_guard_far),write_esr=const offset_of!(Context,el0_write_esr),write_far=const offset_of!(Context,el0_write_far),nx_esr=const offset_of!(Context,el0_nx_esr),nx_far=const offset_of!(Context,el0_nx_far),failure_esr=const offset_of!(Context,el0_failure_esr),failure_far=const offset_of!(Context,el0_failure_far),
 mode=const offset_of!(Context,el0_mode),reject_entry=const offset_of!(Context,el0_reject_entry),reject_phase=const offset_of!(Context,el0_reject_phase),reject_esr=const offset_of!(Context,el0_reject_esr),reject_elr=const offset_of!(Context,el0_reject_elr),reject_selected=const offset_of!(Context,el0_reject_selected),reject_restored=const offset_of!(Context,el0_reject_restored)
);
