//! One low-level COM1 byte writer for early boot and runtime serial records.
//! No allocator, Rust globals or floating point are touched by early output.
use crate::arch::port::{hal_inb,hal_outb};
const BASE:u16=0x3f8;

#[no_mangle]
pub unsafe extern "C" fn serial_init(){
    hal_outb(BASE+1,0x00);
    hal_outb(BASE+3,0x80);
    hal_outb(BASE,0x03);
    hal_outb(BASE+1,0x00);
    hal_outb(BASE+3,0x03);
    hal_outb(BASE+2,0xc7);
    hal_outb(BASE+4,0x0b);
}

#[inline]
pub(crate) unsafe fn write_byte(byte:u8){
    while hal_inb(BASE+5)&0x20==0{}
    hal_outb(BASE,byte);
}
