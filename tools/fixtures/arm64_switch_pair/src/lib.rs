//! Real user-side bounded work shared by two independently linked private
//! native ELF executables. No instruction stream is embedded in the kernel.
#![no_std]

use core::{arch::global_asm, ptr};

static mut MARK: u64 = 0;

// The SDK target deliberately uses softfloat; an explicit architectural
// register-preservation exercise still uses real ARMv8-A SIMD instructions.
// Callee-saved GPR/vector backing and user TLS are restored on ordinary return.
// A timer trap in the loop must preserve x19..x22, NZCV, both lanes of v8/v9,
// SP and TPIDR_EL0 across a switch to an unrelated address space.
global_asm!(
    r#"
    .text
    .arch armv8-a+simd
    .p2align 2
    .global arm64_switch_work
    .type arm64_switch_work,%function
arm64_switch_work:
    sub sp, sp, #80
    stp x19, x20, [sp]
    stp x21, x22, [sp, #16]
    stp q8, q9, [sp, #32]
    mrs x9, TPIDR_EL0
    str x9, [sp, #64]
    mov x19, x0
    mov x20, x1
    mov x22, x1
    mov x21, xzr
    msr TPIDR_EL0, x19
    isb
    dup v8.2d, x19
    mvn x9, x19
    dup v9.2d, x9
1:
    add x21, x21, #1
    eor x10, x19, x21
    add x11, x10, x21
    subs x20, x20, #1
    b.ne 1b
    cmp x21, x22
    b.ne 2f
    mrs x9, TPIDR_EL0
    cmp x9, x19
    b.ne 2f
    umov x9, v8.d[0]
    cmp x9, x19
    b.ne 2f
    umov x9, v8.d[1]
    cmp x9, x19
    b.ne 2f
    mvn x10, x19
    umov x9, v9.d[0]
    cmp x9, x10
    b.ne 2f
    umov x9, v9.d[1]
    cmp x9, x10
    b.ne 2f
    mov x0, #1
    b 3f
2:
    mov x0, #0
3:
    ldr x9, [sp, #64]
    msr TPIDR_EL0, x9
    isb
    ldp q8, q9, [sp, #32]
    ldp x21, x22, [sp, #16]
    ldp x19, x20, [sp]
    add sp, sp, #80
    ret
    .size arm64_switch_work, .-arm64_switch_work
"#
);

extern "C" {
    fn arm64_switch_work(seed: u64, iterations: u64) -> u64;
}

pub fn run(seed: u64, exit_code: i32) -> ! {
    let marker = ptr::addr_of_mut!(MARK);
    unsafe {
        // Both independently loaded images have zeroed BSS and then
        // different real writable data. No shared-memory shortcut.
        if marker.read_volatile() != 0 {
            libdunit::exit(0x71);
        }
        marker.write_volatile(seed);
        if libdunit::yield_now() != 0 || marker.read_volatile() != seed {
            libdunit::exit(0x72);
        }
        if arm64_switch_work(seed, 8_000_000) != 1 || marker.read_volatile() != seed {
            libdunit::exit(0x73);
        }
        marker.write_volatile(!seed);
        if libdunit::yield_now() != 0 || marker.read_volatile() != !seed {
            libdunit::exit(0x74);
        }
    }
    libdunit::exit(exit_code)
}
