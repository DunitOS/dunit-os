//! GS-based CPU-local records. The schema generates the Rust
//! representation from the same fields. BSP prepares AP stack storage before
//! the MP protocol starts them, and each AP writes only its own slot.
use core::sync::atomic::{AtomicBool,Ordering};
use core::ptr::{addr_of_mut,addr_of};
use crate::arch::{local_irq,registers::wrmsr};

include!("cpu_local_layout.rs");
// Derived from the generated GS record, never a second manual offset.
pub(super) const USER_FPU_STATE_OFFSET:usize=core::mem::offset_of!(CpuLocal,user_fpu_state);
const STACK_SIZE:usize=16384;
#[repr(align(16))]
struct Stack([u8;STACK_SIZE]);

static mut LOCALS:[CpuLocal;CPU_LOCAL_CAPACITY]=[CpuLocal::ZERO;CPU_LOCAL_CAPACITY];
static mut BSP_STACK:Stack=Stack([0;STACK_SIZE]);
static INITIALIZED:AtomicBool=AtomicBool::new(false);
extern "C"{fn kernel_cpu_alloc(size:u64,alignment:u64)->u64;}

unsafe fn slot(index:usize)->*mut CpuLocal{
    (addr_of_mut!(LOCALS) as *mut CpuLocal).add(index)
}

#[no_mangle]
pub unsafe extern "C" fn hal_cpu_local_prepare(index:u64)->i32{
    if index==0||index>=CPU_LOCAL_CAPACITY as u64{return 0;}
    let stack=kernel_cpu_alloc(STACK_SIZE as u64,16);
    if stack==0{return 0;}
    let Some(top)=stack.checked_add(STACK_SIZE as u64)else{return 0;};
    addr_of_mut!((*slot(index as usize)).bootstrap_stack_top).write(top);
    1
}
#[no_mangle]
pub unsafe extern "C" fn hal_cpu_local_init(index:u64){
    if index>=CPU_LOCAL_CAPACITY as u64{local_irq::park_forever();}
    let cpu=slot(index as usize);
    addr_of_mut!((*cpu).self_ptr).write(cpu as u64);
    addr_of_mut!((*cpu).index).write(index);
    if index==0{
        let top=(addr_of_mut!(BSP_STACK.0) as *mut u8).add(STACK_SIZE) as u64;
        addr_of_mut!((*cpu).bootstrap_stack_top).write(top);
    }
    if addr_of!((*cpu).bootstrap_stack_top).read()==0{local_irq::park_forever();}
    // IA32_GS_BASE then IA32_KERNEL_GS_BASE, before any GS-indexed entry.
    wrmsr(0xc0000101,cpu as u64);
    wrmsr(0xc0000102,0);
    INITIALIZED.store(true,Ordering::Release);
}

#[no_mangle]
pub unsafe extern "C" fn hal_cpu_index()->u64{
    if !INITIALIZED.load(Ordering::Acquire){return 0;}
    let index:u64;
    core::arch::asm!("mov {}, gs:[{}]",out(reg)index,
        const core::mem::offset_of!(CpuLocal,index),options(nostack,preserves_flags));
    index
}
