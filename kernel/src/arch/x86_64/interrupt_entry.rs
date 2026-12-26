//! Hardware IRQ/exception entries. This assembly is owned by Rust but retains
//! the exact preexisting x86 frame, error-code vectors and escape contract.
use super::cpu_local::USER_FPU_STATE_OFFSET;
use crate::interrupts::InterruptFrame;
use core::mem::{offset_of, size_of};

// The 15 GPR pushes, two synthetic/hardware error fields, and hardware frame
// must agree with the actual handler and the remaining syscall escape path.
const _: () = {
    assert!(size_of::<InterruptFrame>() == 176);
    assert!(
        offset_of!(InterruptFrame, r15) == 0
            && offset_of!(InterruptFrame, r14) == 8
            && offset_of!(InterruptFrame, r13) == 16
            && offset_of!(InterruptFrame, r12) == 24
    );
    assert!(
        offset_of!(InterruptFrame, r11) == 32
            && offset_of!(InterruptFrame, r10) == 40
            && offset_of!(InterruptFrame, r9) == 48
            && offset_of!(InterruptFrame, r8) == 56
    );
    assert!(
        offset_of!(InterruptFrame, rbp) == 64
            && offset_of!(InterruptFrame, rdi) == 72
            && offset_of!(InterruptFrame, rsi) == 80
            && offset_of!(InterruptFrame, rdx) == 88
    );
    assert!(
        offset_of!(InterruptFrame, rcx) == 96
            && offset_of!(InterruptFrame, rbx) == 104
            && offset_of!(InterruptFrame, rax) == 112
    );
    assert!(
        offset_of!(InterruptFrame, int_no) == 120
            && offset_of!(InterruptFrame, err_code) == 128
            && offset_of!(InterruptFrame, rip) == 136
    );
    assert!(
        offset_of!(InterruptFrame, cs) == 144
            && offset_of!(InterruptFrame, rflags) == 152
            && offset_of!(InterruptFrame, rsp) == 160
            && offset_of!(InterruptFrame, ss) == 168
    );
};
const FPU_SAVE_SIZE: usize = 512;
const SAVED_FRAME: usize = FPU_SAVE_SIZE;
const SWAPPED_GS: usize = SAVED_FRAME + 8;
const STACK_RESERVE: usize = SWAPPED_GS + 8;

core::arch::global_asm!(r#"
.pushsection .text.hal_interrupts,"ax",@progbits
.macro dunit_noerr n
.global isr\n
.type isr\n,@function
isr\n:
    push 0
    push \n
    jmp isr_common_stub
.size isr\n, .-isr\n
.endm
.macro dunit_err n
.global isr\n
.type isr\n,@function
isr\n:
    push \n
    jmp isr_common_stub
.size isr\n, .-isr\n
.endm

dunit_noerr 0
dunit_noerr 1
dunit_noerr 2
dunit_noerr 3
dunit_noerr 4
dunit_noerr 5
dunit_noerr 6
dunit_noerr 7
dunit_err 8
dunit_noerr 9
dunit_err 10
dunit_err 11
dunit_err 12
dunit_err 13
dunit_err 14
dunit_noerr 15
dunit_noerr 16
dunit_err 17
dunit_noerr 18
dunit_noerr 19
dunit_noerr 20
dunit_noerr 21
dunit_noerr 22
dunit_noerr 23
dunit_noerr 24
dunit_noerr 25
dunit_noerr 26
dunit_noerr 27
dunit_noerr 28
dunit_noerr 29
dunit_err 30
dunit_noerr 31
.altmacro
.set .Lisr_vector,32
.rept 224
    dunit_noerr %.Lisr_vector
    .set .Lisr_vector,.Lisr_vector+1
.endr
.noaltmacro
.purgem dunit_noerr
.purgem dunit_err

.type isr_common_stub,@function
isr_common_stub:
    // DF may be set inside a backwards user/kernel memmove. IRET still owns
    // the hardware-saved flags; only live handler DF is cleared.
    cld
    push rax
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    // Recover kernel GS even for an NMI in the SWAPGS/IRET window. User
    // FSGSBASE is disabled by machine entry and user GS is lower-half.
    xor r10d,r10d
    mov ecx,0xc0000101
    rdmsr
    test edx,0x80000000
    jnz .Lisr_kernel_gs
    swapgs
    mov r10d,1
.Lisr_kernel_gs:
    lfence
    // Preserve user SIMD durably before any scheduler escape.
    test byte ptr [rsp + {cs_o}], 3
    jz .Lisr_no_user_fpu_save
    mov rax, qword ptr gs:[{user_fpu_o}]
    test rax, rax
    jz .Lisr_no_user_fpu_save
    fxsave [rax]
.Lisr_no_user_fpu_save:
    mov rdi, rsp
    mov rax, rsp
    and rsp, -16
    // Normal returns also preserve interrupted kernel SIMD state.
    sub rsp, {stack_reserve}
    mov [rsp + {saved_frame}], rax
    mov [rsp + {swapped_gs}], r10
    fxsave [rsp]
    call interrupt_handler
    cmp rax, 1
    je .Lisr_escape_user_fault
    cmp rax, 2
    je .Lisr_escape_user_fault
    fxrstor [rsp]
    cmp qword ptr [rsp + {swapped_gs}],0
    je .Lisr_gs_restored
    swapgs
.Lisr_gs_restored:
    mov rsp, [rsp + {saved_frame}]
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
    add rsp, 16
    iretq
.Lisr_escape_user_fault:
    jmp syscall_escape_user_fault
.size isr_common_stub, .-isr_common_stub
.popsection
"#,
    cs_o=const offset_of!(InterruptFrame,cs),user_fpu_o=const USER_FPU_STATE_OFFSET,
    stack_reserve=const STACK_RESERVE,saved_frame=const SAVED_FRAME,swapped_gs=const SWAPPED_GS,
);
