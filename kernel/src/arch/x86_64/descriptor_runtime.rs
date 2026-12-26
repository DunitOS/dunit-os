//! Native GDT/TSS and IDT table construction. Remaining ISR/syscall entry
//! assembly uses exactly these selectors and frame layouts.
use crate::arch::{cpu_local, descriptors::*, local_irq};
use crate::cpu::CPU_CAPACITY;
use core::mem::size_of;
use core::ptr::{addr_of, addr_of_mut};

static mut BSP_STATE: CpuGdt = CpuGdt::ZERO;
static mut STATES: [*mut CpuGdt; CPU_CAPACITY] = [core::ptr::null_mut(); CPU_CAPACITY];
static mut IDT: [IdtEntry; IDT_COUNT] = [IdtEntry::ZERO; IDT_COUNT];
static mut IDT_PTR: TablePointer = TablePointer::ZERO;

extern "C" {
    fn kernel_cpu_alloc(size: u64, alignment: u64) -> u64;
    fn gdt_flush(pointer: u64);
}

#[no_mangle]
pub unsafe extern "C" fn hal_gdt_prepare(index: u64) -> i32 {
    if index == 0 || index >= CPU_CAPACITY as u64 {
        return 0;
    }
    let state = kernel_cpu_alloc(size_of::<CpuGdt>() as u64, 16) as *mut CpuGdt;
    (addr_of_mut!(STATES) as *mut *mut CpuGdt)
        .add(index as usize)
        .write(state);
    i32::from(!state.is_null())
}

// Replacing the standalone assembly unit. This remains a tiny instruction
// boundary because loading CS requires the architectural far return; no GS
// reload, preserving the CPU-local hidden base.
core::arch::global_asm!(
    ".global gdt_flush",
    ".type gdt_flush,@function",
    "gdt_flush:",
    "lgdt [rdi]",
    "mov ax, {kernel_data}",
    "mov ds, ax",
    "mov es, ax",
    "mov fs, ax",
    "mov ss, ax",
    "pop rdi",
    "mov rax, {kernel_code}",
    "push rax",
    "push rdi",
    "retfq",
    ".size gdt_flush, .-gdt_flush",
    kernel_data = const KERNEL_DATA,
    kernel_code = const KERNEL_CODE,
);
#[no_mangle]
pub unsafe extern "C" fn gdt_load_tss(selector: u16) {
    core::arch::asm!("ltr {0:x}",in(reg)selector,options(nostack));
}
#[no_mangle]
pub unsafe extern "C" fn idt_flush(pointer: u64) {
    core::arch::asm!("lidt [{}]",in(reg)pointer,options(nostack));
}

#[no_mangle]
pub unsafe extern "C" fn hal_init_gdt() {
    let index = cpu_local::hal_cpu_index() as usize;
    if index >= CPU_CAPACITY {
        local_irq::park_forever();
    }
    let slot = (addr_of_mut!(STATES) as *mut *mut CpuGdt).add(index);
    if index == 0 {
        slot.write(addr_of_mut!(BSP_STATE));
    }
    let state = slot.read();
    if state.is_null() {
        local_irq::park_forever();
    }
    let gdt = addr_of_mut!((*state).gdt);
    let tss = addr_of_mut!((*state).tss);
    let pointer = addr_of_mut!((*state).pointer);
    let (lo, hi) = {
        let gate = tss_gate(tss as u64, (size_of::<Tss>() - 1) as u32);
        (gate[0], gate[1])
    };
    gdt.write([
        0,
        segment(0, 0xffff_ffff, 0x9a, 0xa0),
        segment(0, 0xffff_ffff, 0x92, 0xa0),
        segment(0, 0xffff_ffff, 0xfa, 0xa0),
        segment(0, 0xffff_ffff, 0xf2, 0xa0),
        lo,
        hi,
    ]);
    pointer.write(TablePointer {
        limit: (size_of::<[u64; 7]>() - 1) as u16,
        base: gdt as u64,
    });
    // Packed TSS fields use unaligned raw writes (no Rust references).
    addr_of_mut!((*tss).rsp0)
        .write_unaligned((addr_of_mut!((*state).irq_stack) as *mut u8).add(STACK_SIZE) as u64);
    addr_of_mut!((*tss).ist1)
        .write_unaligned((addr_of_mut!((*state).df_stack) as *mut u8).add(STACK_SIZE) as u64);
    addr_of_mut!((*tss).ist2)
        .write_unaligned((addr_of_mut!((*state).nmi_stack) as *mut u8).add(STACK_SIZE) as u64);
    addr_of_mut!((*tss).iomap_base).write_unaligned(size_of::<Tss>() as u16);
    gdt_flush(pointer as u64);
    gdt_load_tss(TSS_SELECTOR);
}

macro_rules! vector_table{
    ($($name:ident,)*)=>{
        extern "C"{$(fn $name();)*}
        static ISR_TABLE:[unsafe extern "C" fn();IDT_COUNT]=[$($name,)*];
    }
}
vector_table!(
    isr0, isr1, isr2, isr3, isr4, isr5, isr6, isr7, isr8, isr9, isr10, isr11, isr12, isr13, isr14,
    isr15, isr16, isr17, isr18, isr19, isr20, isr21, isr22, isr23, isr24, isr25, isr26, isr27,
    isr28, isr29, isr30, isr31, isr32, isr33, isr34, isr35, isr36, isr37, isr38, isr39, isr40,
    isr41, isr42, isr43, isr44, isr45, isr46, isr47, isr48, isr49, isr50, isr51, isr52, isr53,
    isr54, isr55, isr56, isr57, isr58, isr59, isr60, isr61, isr62, isr63, isr64, isr65, isr66,
    isr67, isr68, isr69, isr70, isr71, isr72, isr73, isr74, isr75, isr76, isr77, isr78, isr79,
    isr80, isr81, isr82, isr83, isr84, isr85, isr86, isr87, isr88, isr89, isr90, isr91, isr92,
    isr93, isr94, isr95, isr96, isr97, isr98, isr99, isr100, isr101, isr102, isr103, isr104,
    isr105, isr106, isr107, isr108, isr109, isr110, isr111, isr112, isr113, isr114, isr115, isr116,
    isr117, isr118, isr119, isr120, isr121, isr122, isr123, isr124, isr125, isr126, isr127, isr128,
    isr129, isr130, isr131, isr132, isr133, isr134, isr135, isr136, isr137, isr138, isr139, isr140,
    isr141, isr142, isr143, isr144, isr145, isr146, isr147, isr148, isr149, isr150, isr151, isr152,
    isr153, isr154, isr155, isr156, isr157, isr158, isr159, isr160, isr161, isr162, isr163, isr164,
    isr165, isr166, isr167, isr168, isr169, isr170, isr171, isr172, isr173, isr174, isr175, isr176,
    isr177, isr178, isr179, isr180, isr181, isr182, isr183, isr184, isr185, isr186, isr187, isr188,
    isr189, isr190, isr191, isr192, isr193, isr194, isr195, isr196, isr197, isr198, isr199, isr200,
    isr201, isr202, isr203, isr204, isr205, isr206, isr207, isr208, isr209, isr210, isr211, isr212,
    isr213, isr214, isr215, isr216, isr217, isr218, isr219, isr220, isr221, isr222, isr223, isr224,
    isr225, isr226, isr227, isr228, isr229, isr230, isr231, isr232, isr233, isr234, isr235, isr236,
    isr237, isr238, isr239, isr240, isr241, isr242, isr243, isr244, isr245, isr246, isr247, isr248,
    isr249, isr250, isr251, isr252, isr253, isr254, isr255,
);

#[no_mangle]
pub unsafe extern "C" fn hal_init_idt() {
    let table = addr_of_mut!(IDT) as *mut IdtEntry;
    for (vector, handler) in ISR_TABLE.iter().enumerate() {
        table.add(vector).write(IdtEntry::gate(
            *handler as usize as u64,
            KERNEL_CODE,
            0x8e,
            ist_for_vector(vector),
        ));
    }
    // IDT is immutable after BSP construction; APs only load its pointer.
    addr_of_mut!(IDT_PTR).write(TablePointer {
        limit: (size_of::<[IdtEntry; IDT_COUNT]>() - 1) as u16,
        base: table as u64,
    });
    hal_load_idt();
}
#[no_mangle]
pub unsafe extern "C" fn hal_load_idt() {
    idt_flush(addr_of!(IDT_PTR) as u64);
}
