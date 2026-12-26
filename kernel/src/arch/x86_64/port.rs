//! x86 isolated I/O instructions. These exports preserve the internal ABI
//! used by the remaining C entry/control code, with no C implementation.
use core::arch::asm;

#[no_mangle]
pub unsafe extern "C" fn hal_inb(port:u16)->u8{
    let value:u8;
    asm!("in al, dx",in("dx")port,out("al")value,options(nomem,nostack,preserves_flags));
    value
}
#[no_mangle]
pub unsafe extern "C" fn hal_outb(port:u16,value:u8){
    asm!("out dx, al",in("dx")port,in("al")value,options(nomem,nostack,preserves_flags));
}
#[no_mangle]
pub unsafe extern "C" fn hal_inw(port:u16)->u16{
    let value:u16;
    asm!("in ax, dx",in("dx")port,out("ax")value,options(nomem,nostack,preserves_flags));
    value
}
#[no_mangle]
pub unsafe extern "C" fn hal_outw(port:u16,value:u16){
    asm!("out dx, ax",in("dx")port,in("ax")value,options(nomem,nostack,preserves_flags));
}
#[no_mangle]
pub unsafe extern "C" fn hal_inl(port:u16)->u32{
    let value:u32;
    asm!("in eax, dx",in("dx")port,out("eax")value,options(nomem,nostack,preserves_flags));
    value
}
#[no_mangle]
pub unsafe extern "C" fn hal_outl(port:u16,value:u32){
    asm!("out dx, eax",in("dx")port,in("eax")value,options(nomem,nostack,preserves_flags));
}
