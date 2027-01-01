//! x86 platform initialization preserving the original controller programming
//! order and mask policy. GDT/IDT/syscall assembly remains transitional.
use crate::arch::{cpu_local,local_irq,port::hal_outb};
extern "C"{fn hal_init_gdt();fn hal_init_idt();fn syscall_init();}

#[no_mangle]
pub unsafe extern "C" fn hal_enable_interrupts(){local_irq::enable()}
#[no_mangle]
pub unsafe extern "C" fn hal_disable_interrupts(){local_irq::disable()}

#[no_mangle]
pub unsafe extern "C" fn hal_init(){
    cpu_local::hal_cpu_local_init(0);
    hal_init_gdt();
    hal_init_idt();
    syscall_init();

    for (port,value) in [
        (0x20,0x11),(0xa0,0x11),(0x21,0x20),(0xa1,0x28),
        (0x21,0x04),(0xa1,0x02),(0x21,0x01),(0xa1,0x01),
        // Input routing is not known until the checked FADT is available.
        // Leave both PICs masked until kernel hardware initialization.
        (0x21,0xff),(0xa1,0xff),
    ] {hal_outb(port,value);}
    local_irq::enable();
}
