//! Pure tests of the exact Rust x86 boot selection and Limine wire layout.
#![allow(dead_code)]
// Only the common prefix of the framebuffer structure crosses this boundary.
#[repr(C)]
pub struct LimineFramebuffer {
    address: *mut u8,
    width: u64,
    height: u64,
    pitch: u64,
    bpp: u16,
    memory_model: u8,
    red_mask_size: u8,
    red_mask_shift: u8,
    green_mask_size: u8,
    green_mask_shift: u8,
    blue_mask_size: u8,
    blue_mask_shift: u8,
}
#[path = "../kernel/src/arch/x86_64/boot_options.rs"]
mod boot_options;
#[path = "../kernel/src/arch/x86_64/limine.rs"]
mod limine;
