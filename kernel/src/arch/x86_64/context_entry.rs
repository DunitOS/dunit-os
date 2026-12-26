//! The existing cooperative context-switch frame. The symbol is retained even
//! though current process dispatch uses the syscall/context-return entry path.
//! No compiler-generated prologue or epilogue may touch these saved registers.
use crate::process::CpuContext;
use core::mem::{offset_of, size_of};

// The remaining syscall assembly also consumes this established frame layout.
// A field reorder must not silently change either entry ABI.
const _: () = {
    assert!(size_of::<CpuContext>() == 144);
    assert!(
        offset_of!(CpuContext, rax) == 0
            && offset_of!(CpuContext, rbx) == 8
            && offset_of!(CpuContext, rcx) == 16
            && offset_of!(CpuContext, rdx) == 24
    );
    assert!(
        offset_of!(CpuContext, rsi) == 32
            && offset_of!(CpuContext, rdi) == 40
            && offset_of!(CpuContext, rbp) == 48
            && offset_of!(CpuContext, rsp) == 56
    );
    assert!(
        offset_of!(CpuContext, r8) == 64
            && offset_of!(CpuContext, r9) == 72
            && offset_of!(CpuContext, r10) == 80
            && offset_of!(CpuContext, r11) == 88
    );
    assert!(
        offset_of!(CpuContext, r12) == 96
            && offset_of!(CpuContext, r13) == 104
            && offset_of!(CpuContext, r14) == 112
            && offset_of!(CpuContext, r15) == 120
    );
    assert!(offset_of!(CpuContext, rip) == 128 && offset_of!(CpuContext, rflags) == 136);
};

core::arch::global_asm!(r#"
.pushsection .text.hal_context_switch,"ax",@progbits
.global switch_context_asm
.type switch_context_asm,@function
switch_context_asm:
    mov [rdi + {rax_o}], rax
    mov [rdi + {rbx_o}], rbx
    mov [rdi + {rcx_o}], rcx
    mov [rdi + {rdx_o}], rdx
    mov [rdi + {rsi_o}], rsi
    mov [rdi + {rdi_o}], rdi
    mov [rdi + {rbp_o}], rbp
    mov [rdi + {rsp_o}], rsp
    mov [rdi + {r8_o}], r8
    mov [rdi + {r9_o}], r9
    mov [rdi + {r10_o}], r10
    mov [rdi + {r11_o}], r11
    mov [rdi + {r12_o}], r12
    mov [rdi + {r13_o}], r13
    mov [rdi + {r14_o}], r14
    mov [rdi + {r15_o}], r15
    lea rax, [rip + .Lctx_return]
    mov [rdi + {rip_o}], rax
    pushfq
    pop rax
    mov [rdi + {flags_o}], rax

    mov rax, [rsi + {rax_o}]
    mov rbx, [rsi + {rbx_o}]
    mov rcx, [rsi + {rcx_o}]
    mov rdx, [rsi + {rdx_o}]
    mov rbp, [rsi + {rbp_o}]
    mov rsp, [rsi + {rsp_o}]
    mov r8, [rsi + {r8_o}]
    mov r9, [rsi + {r9_o}]
    mov r10, [rsi + {r10_o}]
    mov r11, [rsi + {r11_o}]
    mov r12, [rsi + {r12_o}]
    mov r13, [rsi + {r13_o}]
    mov r14, [rsi + {r14_o}]
    mov r15, [rsi + {r15_o}]
    mov rdi, [rsi + {rdi_o}]
    push qword ptr [rsi + {flags_o}]
    popfq
    push qword ptr [rsi + {rip_o}]
    mov rsi, [rsi + {rsi_o}]
    ret
.Lctx_return:
    ret
.size switch_context_asm, .-switch_context_asm
.popsection
"#,
    rax_o=const offset_of!(CpuContext,rax),rbx_o=const offset_of!(CpuContext,rbx),
    rcx_o=const offset_of!(CpuContext,rcx),rdx_o=const offset_of!(CpuContext,rdx),
    rsi_o=const offset_of!(CpuContext,rsi),rdi_o=const offset_of!(CpuContext,rdi),
    rbp_o=const offset_of!(CpuContext,rbp),rsp_o=const offset_of!(CpuContext,rsp),
    r8_o=const offset_of!(CpuContext,r8),r9_o=const offset_of!(CpuContext,r9),
    r10_o=const offset_of!(CpuContext,r10),r11_o=const offset_of!(CpuContext,r11),
    r12_o=const offset_of!(CpuContext,r12),r13_o=const offset_of!(CpuContext,r13),
    r14_o=const offset_of!(CpuContext,r14),r15_o=const offset_of!(CpuContext,r15),
    rip_o=const offset_of!(CpuContext,rip),flags_o=const offset_of!(CpuContext,rflags),
);
