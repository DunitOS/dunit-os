//! The last x86 hardware entry/return boundary, owned by Rust. All instruction
//! sequences and both feature variants preserve the previous syscall ABI,
//! CPU-local/CPU-context offsets, IRET selectors and IRQ return markers.
use super::cpu_local::offsets;
use crate::process::CpuContext;
use core::mem::offset_of;
// Existing GDT user code/data indexes, with CPL3 selector RPL.
const USER_CODE_SELECTOR: u16 = (3 << 3) | 3;
const USER_DATA_SELECTOR: u16 = (4 << 3) | 3;
core::arch::global_asm!(r#"
.pushsection .text.hal_syscalls,"ax",@progbits


.if {irq_probe}

    // Call while the resumed RAX is saved. Use the current entry marker to
    // recognize measured syscalls even after updating the start counter.
.macro record_irq_return
    cmp qword ptr gs:[{cpu_syscall_irq_entry}], 0
    je .Lsys_record_irq_done\@
    mov rax, [rip + syscall_irq_probe_counter]
    mov rax, [rax]
    sub rax, gs:[{cpu_syscall_irq_start}]
    mov gs:[{cpu_syscall_irq_last_return}], rax
    mov rax, gs:[{cpu_syscall_irq_entry}]
    mov gs:[{cpu_syscall_irq_last_entry}], rax
.Lsys_record_irq_done\@:
.endm
.endif


.global syscall_entry
.type syscall_entry,@function
syscall_entry:
.Lsys_entry_address:
    swapgs
    lfence
    // SYSCALL leaves the user return RIP in RCX and RFLAGS in R11.
    // It does not switch stacks, so use the selected process kernel stack when
    // the kernel has installed one, otherwise fall back to a private bootstrap
    // syscall stack. Entry scratch and selected/escape stacks are CPU-local;
    // this mechanism does not itself enable parallel task dispatch.
    mov gs:[{cpu_syscall_saved_rax}], rax
.if {irq_probe}
    mov qword ptr gs:[{cpu_syscall_irq_entry}], 0
    mov qword ptr gs:[{cpu_syscall_irq_start}], 0
    cmp rax, [rip + syscall_irq_probe_number]
    jne .Lsys_syscall_entry_entry_started
    mov rax, [rip + syscall_irq_probe_counter]
    test rax, rax
    jz .Lsys_syscall_entry_entry_started
    mov rax, [rax]
    mov gs:[{cpu_syscall_irq_start}], rax
.Lsys_syscall_entry_entry_started:
.endif
    mov gs:[{cpu_syscall_user_rsp}], rsp
    mov gs:[{cpu_syscall_saved_rbx}], rbx
    mov gs:[{cpu_syscall_saved_rcx}], rcx
    mov gs:[{cpu_syscall_saved_rdx}], rdx
    mov gs:[{cpu_syscall_saved_rsi}], rsi
    mov gs:[{cpu_syscall_saved_rdi}], rdi
    mov gs:[{cpu_syscall_saved_rbp}], rbp
    mov gs:[{cpu_syscall_saved_r8}], r8
    mov gs:[{cpu_syscall_saved_r9}], r9
    mov gs:[{cpu_syscall_saved_r10}], r10
    mov gs:[{cpu_syscall_saved_r11}], r11
    mov gs:[{cpu_syscall_saved_r12}], r12
    mov gs:[{cpu_syscall_saved_r13}], r13
    mov gs:[{cpu_syscall_saved_r14}], r14
    mov gs:[{cpu_syscall_saved_r15}], r15
    mov rax, gs:[{cpu_user_fpu_state}]
    test rax, rax
    jz .Lsys_syscall_entry_fpu_saved
    fxsave [rax]
.Lsys_syscall_entry_fpu_saved:
    mov rsp, gs:[{cpu_syscall_selected_stack_top}]
    test rsp, rsp
    jnz .Lsys_syscall_entry_stack_selected
    mov rsp, gs:[{cpu_bootstrap_stack_top}]
.Lsys_syscall_entry_stack_selected:
    and rsp, -16
    mov rax, gs:[{cpu_syscall_saved_rax}]

    push rcx
    push r11
    push rdi
    push rsi
    push rdx
    push r10
    push r8
    push r9

    // Userspace ABI:
    //   rax=syscall number, rdi/rsi/rdx/r10/r8/r9=args 0..5
    // Rust extern "C" ABI:
    //   rdi/rsi/rdx/rcx/r8/r9=args 0..5, additional args on stack
    // The first Rust argument is the syscall number, so userspace arg5 is
    // passed as the first stack argument.
    mov r10, [rsp]  // user arg5
    mov r9, [rsp + 8]  // user arg4
    mov r8, [rsp + 16]  // user arg3
    mov rcx, [rsp + 24]  // user arg2
    mov rdx, [rsp + 32]  // user arg1
    mov rsi, [rsp + 40]  // user arg0
    mov rdi, rax

    sub rsp, 8
    push r10

    // All entry scratch, user FPU state and the private kernel stack are ready.
    // IRQ handlers may observe progress but never escape a CPL0 frame.
.if {irq_probe}
    cmp qword ptr gs:[{cpu_syscall_irq_start}], 0
    je .Lsys_syscall_entry_entry_sampled
    mov rax, [rip + syscall_irq_probe_counter]
    mov rax, [rax]
    sub rax, gs:[{cpu_syscall_irq_start}]
    mov gs:[{cpu_syscall_irq_entry}], rax
.Lsys_syscall_entry_entry_sampled:
.endif
    sti
    call syscall_handler
    mov [rsp + 8], rax
.Lsys_syscall_entry_retry_return:
    // Give the return policy an epoch to process with IF enabled. An
    // ordinary IPI in this CPL0 window can publish a later epoch, but it
    // cannot replace the active syscall frame.
    call syscall_pending_reschedule
    mov [rsp], rax
    mov rsi, rax
    mov rdi, [rsp + 8]
    sti
    call syscall_return_boundary
    cli
    mov [rsp + 8], rax
.if {irq_probe}
    cmp qword ptr gs:[{cpu_syscall_irq_entry}], 0
    je .Lsys_syscall_entry_return_started
    mov rax, [rip + syscall_irq_probe_counter]
    mov rax, [rax]
    mov gs:[{cpu_syscall_irq_start}], rax
.Lsys_syscall_entry_return_started:
.endif
    // This final boundary only reads CPU-local state. An IRQ that becomes
    // pending from here on is delivered after IRET or the HAL handback.
    call syscall_pending_reschedule
    cmp rax, [rsp]
    jne .Lsys_syscall_entry_retry_return
    mov rax, [rsp + 8]

    add rsp, 16

    pop r9
    pop r8
    pop r10
    pop rdx
    pop rsi
    pop rdi
    pop r11
    pop rcx

    cmp rax, [rip + syscall_smoke_return_magic]
    jne .Lsys_syscall_entry_return_to_user
    cmp qword ptr gs:[{cpu_syscall_smoke_active}], 1
    jne .Lsys_syscall_entry_return_to_user
    mov qword ptr gs:[{cpu_syscall_smoke_active}], 0
    mov rsp, gs:[{cpu_syscall_smoke_kernel_rsp}]
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbp
    pop rbx
.if {irq_probe}
    push rax
    record_irq_return
    pop rax
.endif
    sti
    ret

.Lsys_syscall_entry_return_to_user:
    // Return with IRETQ instead of SYSRET because the current GDT layout has
    // user code before user data, which is not compatible with SYSRET's fixed
    // selector derivation rules.
    push {user_data}
    push qword ptr gs:[{cpu_syscall_user_rsp}]
    push r11
    push {user_code}
    push rcx
    push rax
    mov rax, gs:[{cpu_user_fpu_state}]
    test rax, rax
    jz .Lsys_syscall_entry_fpu_restored
    fxrstor [rax]
.Lsys_syscall_entry_fpu_restored:
.if {irq_probe}
    record_irq_return
.endif
    pop rax
    swapgs
    iretq

.if {irq_probe}
.global hal_take_syscall_irq_sample
.type hal_take_syscall_irq_sample,@function
hal_take_syscall_irq_sample:
    mov rax, gs:[{cpu_syscall_irq_last_entry}]
    mov [rdi], rax
    mov rax, gs:[{cpu_syscall_irq_last_return}]
    mov [rdi + 8], rax
    mov qword ptr gs:[{cpu_syscall_irq_last_return}], 0
    ret
.endif

.global set_user_fpu_state
.type set_user_fpu_state,@function
set_user_fpu_state:
    mov gs:[{cpu_user_fpu_state}], rdi
    ret

.global set_fs_base
.type set_fs_base,@function
set_fs_base:
    mov rax, rdi
    mov rdx, rax
    shr rdx, 32
    mov ecx, 0xC0000100
    wrmsr
    ret

.global get_fs_base
.type get_fs_base,@function
get_fs_base:
    mov ecx, 0xC0000100
    rdmsr
    shl rdx, 32
    or rax, rdx
    ret

.global syscall_init
.type syscall_init,@function
syscall_init:
    // EFER.SCE = enable SYSCALL/SYSRET instructions.
    mov ecx, 0xC0000080
    rdmsr
    or eax, 1
    wrmsr

    // STAR: kernel CS is 0x08. The upper user selector field is left matching
    // the current GDT even though syscall_entry returns via IRETQ.
    mov ecx, 0xC0000081
    rdmsr
    mov eax, 0
    mov edx, 0x00180008
    wrmsr

    // LSTAR = syscall entry point.
    mov ecx, 0xC0000082
    lea rax, [rip + .Lsys_entry_address]
    mov rdx, rax
    shr rdx, 32
    wrmsr

    // SFMASK: clear IF and DF for the kernel C/Rust ABI. SYSCALL saves
    // the original user flags in R11; IRET restores those unchanged.
    mov ecx, 0xC0000084
    mov eax, 0x00000600
    xor edx, edx
    wrmsr

    ret

.global syscall_set_kernel_stack_top
.type syscall_set_kernel_stack_top,@function
syscall_set_kernel_stack_top:
    and rdi, -16
    mov gs:[{cpu_syscall_selected_stack_top}], rdi
    ret

.global syscall_reset_kernel_stack
.type syscall_reset_kernel_stack,@function
syscall_reset_kernel_stack:
    mov qword ptr gs:[{cpu_syscall_selected_stack_top}], 0
    ret

.global syscall_get_escape_kernel_rsp
.type syscall_get_escape_kernel_rsp,@function
syscall_get_escape_kernel_rsp:
    mov rax, gs:[{cpu_syscall_smoke_kernel_rsp}]
    ret

.global syscall_get_escape_active
.type syscall_get_escape_active,@function
syscall_get_escape_active:
    mov rax, gs:[{cpu_syscall_smoke_active}]
    ret

.global syscall_get_user_rsp
.type syscall_get_user_rsp,@function
syscall_get_user_rsp:
    mov rax, gs:[{cpu_syscall_user_rsp}]
    ret

.global syscall_restore_escape_state
.type syscall_restore_escape_state,@function
syscall_restore_escape_state:
    mov gs:[{cpu_syscall_smoke_kernel_rsp}], rdi
    mov gs:[{cpu_syscall_smoke_active}], rsi
    ret

.global syscall_capture_user_context
.type syscall_capture_user_context,@function
syscall_capture_user_context:
    // Rust extern "C":
    //   rdi = *mut CpuContext
    //   rsi = resumed syscall return value
    mov [rdi + {ctx_rax}], rsi
    mov rax, gs:[{cpu_syscall_saved_rbx}]
    mov [rdi + {ctx_rbx}], rax
    mov rax, gs:[{cpu_syscall_saved_rcx}]
    mov [rdi + {ctx_rcx}], rax
    mov rax, gs:[{cpu_syscall_saved_rdx}]
    mov [rdi + {ctx_rdx}], rax
    mov rax, gs:[{cpu_syscall_saved_rsi}]
    mov [rdi + {ctx_rsi}], rax
    mov rax, gs:[{cpu_syscall_saved_rdi}]
    mov [rdi + {ctx_rdi}], rax
    mov rax, gs:[{cpu_syscall_saved_rbp}]
    mov [rdi + {ctx_rbp}], rax
    mov rax, gs:[{cpu_syscall_user_rsp}]
    mov [rdi + {ctx_rsp}], rax
    mov rax, gs:[{cpu_syscall_saved_r8}]
    mov [rdi + {ctx_r8}], rax
    mov rax, gs:[{cpu_syscall_saved_r9}]
    mov [rdi + {ctx_r9}], rax
    mov rax, gs:[{cpu_syscall_saved_r10}]
    mov [rdi + {ctx_r10}], rax
    mov rax, gs:[{cpu_syscall_saved_r11}]
    mov [rdi + {ctx_r11}], rax
    mov rax, gs:[{cpu_syscall_saved_r12}]
    mov [rdi + {ctx_r12}], rax
    mov rax, gs:[{cpu_syscall_saved_r13}]
    mov [rdi + {ctx_r13}], rax
    mov rax, gs:[{cpu_syscall_saved_r14}]
    mov [rdi + {ctx_r14}], rax
    mov rax, gs:[{cpu_syscall_saved_r15}]
    mov [rdi + {ctx_r15}], rax
    mov rax, gs:[{cpu_syscall_saved_rcx}]
    mov [rdi + {ctx_rip}], rax
    mov rax, gs:[{cpu_syscall_saved_r11}]
    mov [rdi + {ctx_rflags}], rax
    ret

.global syscall_restart_user_context
.type syscall_restart_user_context,@function
syscall_restart_user_context:
    // Rust extern "C": rdi = *mut CpuContext.
    // Like syscall_capture_user_context, but set up to RE-EXECUTE the syscall on
    // resume instead of returning past it: rax = the original syscall number and
    // rip = the `syscall` instruction itself (saved return rip - 2 bytes). Used
    // by blocking syscalls (pipe read/write) that must re-run and recompute their
    // result on wake, not return a value captured at block time.
    mov rax, gs:[{cpu_syscall_saved_rax}]
    mov [rdi + {ctx_rax}], rax  // rax = original syscall number
    mov rax, gs:[{cpu_syscall_saved_rbx}]
    mov [rdi + {ctx_rbx}], rax
    mov rax, gs:[{cpu_syscall_saved_rcx}]
    mov [rdi + {ctx_rcx}], rax
    mov rax, gs:[{cpu_syscall_saved_rdx}]
    mov [rdi + {ctx_rdx}], rax
    mov rax, gs:[{cpu_syscall_saved_rsi}]
    mov [rdi + {ctx_rsi}], rax
    mov rax, gs:[{cpu_syscall_saved_rdi}]
    mov [rdi + {ctx_rdi}], rax
    mov rax, gs:[{cpu_syscall_saved_rbp}]
    mov [rdi + {ctx_rbp}], rax
    mov rax, gs:[{cpu_syscall_user_rsp}]
    mov [rdi + {ctx_rsp}], rax
    mov rax, gs:[{cpu_syscall_saved_r8}]
    mov [rdi + {ctx_r8}], rax
    mov rax, gs:[{cpu_syscall_saved_r9}]
    mov [rdi + {ctx_r9}], rax
    mov rax, gs:[{cpu_syscall_saved_r10}]
    mov [rdi + {ctx_r10}], rax
    mov rax, gs:[{cpu_syscall_saved_r11}]
    mov [rdi + {ctx_r11}], rax
    mov rax, gs:[{cpu_syscall_saved_r12}]
    mov [rdi + {ctx_r12}], rax
    mov rax, gs:[{cpu_syscall_saved_r13}]
    mov [rdi + {ctx_r13}], rax
    mov rax, gs:[{cpu_syscall_saved_r14}]
    mov [rdi + {ctx_r14}], rax
    mov rax, gs:[{cpu_syscall_saved_r15}]
    mov [rdi + {ctx_r15}], rax
    mov rax, gs:[{cpu_syscall_saved_rcx}]
    sub rax, 2  // rip = the 2-byte `syscall` instruction
    mov [rdi + {ctx_rip}], rax
    mov rax, gs:[{cpu_syscall_saved_r11}]
    mov [rdi + {ctx_rflags}], rax
    ret

.global syscall_escape_user_fault
.type syscall_escape_user_fault,@function
syscall_escape_user_fault:
    cmp qword ptr gs:[{cpu_syscall_smoke_active}], 1
    jne .Lsys_syscall_escape_user_fault_halt
    mov qword ptr gs:[{cpu_syscall_smoke_active}], 0
    mov rsp, gs:[{cpu_syscall_smoke_kernel_rsp}]
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbp
    pop rbx
    sti
    ret
.Lsys_syscall_escape_user_fault_halt:
    cli
    hlt
    jmp .Lsys_syscall_escape_user_fault_halt

.global run_user_syscall_smoke
.type run_user_syscall_smoke,@function
run_user_syscall_smoke:
    // Called from Rust as an extern "C" function. The user payload can clobber
    // SysV callee-saved registers before returning through the syscall
    // trampoline, so preserve the kernel caller's callee-saved state here.
    push rbx
    push rbp
    push r12
    push r13
    push r14
    push r15
    mov gs:[{cpu_syscall_smoke_kernel_rsp}], rsp
    mov qword ptr gs:[{cpu_syscall_smoke_active}], 1
    mov rax, rdi
    mov rbx, rsi

    push {user_data}
    push rbx
    pushfq
    pop rcx
    or rcx, 0x200
    push rcx
    push {user_code}
    push rax
    xor rax, rax
    xor rcx, rcx
    xor rdx, rdx
    xor rsi, rsi
    xor rdi, rdi
    xor r8, r8
    xor r9, r9
    xor r10, r10
    xor r11, r11
    swapgs
    iretq

.global run_user_process
.type run_user_process,@function
run_user_process:
    // Rust extern "C":
    //   rdi=entry, rsi=user_stack, rdx=argc, rcx=argv, r8=envp
    // Userspace entry ABI:
    //   stack points at the argc/argv/envp block,
    //   rdi=argc, rsi=argv, rdx=envp for tiny no-libc programs.
    push rbx
    push rbp
    push r12
    push r13
    push r14
    push r15
    mov gs:[{cpu_syscall_smoke_kernel_rsp}], rsp
    mov qword ptr gs:[{cpu_syscall_smoke_active}], 1
    mov rax, rdi
    mov rbx, rsi
    mov r12, rdx
    mov r13, rcx
    mov r14, r8

    push {user_data}
    push rbx
    pushfq
    pop rcx
    or rcx, 0x200
    push rcx
    push {user_code}
    push rax
    xor rax, rax
    xor rcx, rcx
    mov rdi, r12
    mov rsi, r13
    mov rdx, r14
    xor r8, r8
    xor r9, r9
    xor r10, r10
    xor r11, r11
    xor r12, r12
    xor r13, r13
    xor r14, r14
    swapgs
    iretq

.global run_user_context
.type run_user_context,@function
run_user_context:
    // Rust extern "C":
    //   rdi = *const CpuContext
    push rbx
    push rbp
    push r12
    push r13
    push r14
    push r15
    mov gs:[{cpu_syscall_smoke_kernel_rsp}], rsp
    mov qword ptr gs:[{cpu_syscall_smoke_active}], 1
    mov rbx, rdi
    mov rax, gs:[{cpu_user_fpu_state}]
    test rax, rax
    jz .Lsys_run_user_context_no_user_fpu
    fxrstor [rax]
.Lsys_run_user_context_no_user_fpu:

    mov rax, [rbx + {ctx_rax}]
    mov rcx, [rbx + {ctx_rcx}]
    mov rdx, [rbx + {ctx_rdx}]
    mov rsi, [rbx + {ctx_rsi}]
    mov rdi, [rbx + {ctx_rdi}]
    mov rbp, [rbx + {ctx_rbp}]
    mov r8, [rbx + {ctx_r8}]
    mov r9, [rbx + {ctx_r9}]
    mov r10, [rbx + {ctx_r10}]
    mov r11, [rbx + {ctx_r11}]
    mov r12, [rbx + {ctx_r12}]
    mov r13, [rbx + {ctx_r13}]
    mov r14, [rbx + {ctx_r14}]
    mov r15, [rbx + {ctx_r15}]

    push {user_data}
    push qword ptr [rbx + {ctx_rsp}]
    push qword ptr [rbx + {ctx_rflags}]
    push {user_code}
    push qword ptr [rbx + {ctx_rip}]
    mov rbx, [rbx + {ctx_rbx}]
    swapgs
    iretq

.if {irq_probe}
.purgem record_irq_return
.endif
.popsection
.pushsection .rodata.hal_syscalls,"a",@progbits
.balign 8
syscall_smoke_return_magic:
    .quad 0x0051595343414C4C
.popsection
"#,
    irq_probe=const cfg!(feature="boot-smoke-tests") as usize,
    user_code=const USER_CODE_SELECTOR,
    user_data=const USER_DATA_SELECTOR,
    cpu_bootstrap_stack_top=const offsets::BOOTSTRAP_STACK_TOP,
    cpu_syscall_irq_entry=const offsets::SYSCALL_IRQ_ENTRY,
    cpu_syscall_irq_last_entry=const offsets::SYSCALL_IRQ_LAST_ENTRY,
    cpu_syscall_irq_last_return=const offsets::SYSCALL_IRQ_LAST_RETURN,
    cpu_syscall_irq_start=const offsets::SYSCALL_IRQ_START,
    cpu_syscall_saved_r10=const offsets::SYSCALL_SAVED_R10,
    cpu_syscall_saved_r11=const offsets::SYSCALL_SAVED_R11,
    cpu_syscall_saved_r12=const offsets::SYSCALL_SAVED_R12,
    cpu_syscall_saved_r13=const offsets::SYSCALL_SAVED_R13,
    cpu_syscall_saved_r14=const offsets::SYSCALL_SAVED_R14,
    cpu_syscall_saved_r15=const offsets::SYSCALL_SAVED_R15,
    cpu_syscall_saved_r8=const offsets::SYSCALL_SAVED_R8,
    cpu_syscall_saved_r9=const offsets::SYSCALL_SAVED_R9,
    cpu_syscall_saved_rax=const offsets::SYSCALL_SAVED_RAX,
    cpu_syscall_saved_rbp=const offsets::SYSCALL_SAVED_RBP,
    cpu_syscall_saved_rbx=const offsets::SYSCALL_SAVED_RBX,
    cpu_syscall_saved_rcx=const offsets::SYSCALL_SAVED_RCX,
    cpu_syscall_saved_rdi=const offsets::SYSCALL_SAVED_RDI,
    cpu_syscall_saved_rdx=const offsets::SYSCALL_SAVED_RDX,
    cpu_syscall_saved_rsi=const offsets::SYSCALL_SAVED_RSI,
    cpu_syscall_selected_stack_top=const offsets::SYSCALL_SELECTED_STACK_TOP,
    cpu_syscall_smoke_active=const offsets::SYSCALL_SMOKE_ACTIVE,
    cpu_syscall_smoke_kernel_rsp=const offsets::SYSCALL_SMOKE_KERNEL_RSP,
    cpu_syscall_user_rsp=const offsets::SYSCALL_USER_RSP,
    cpu_user_fpu_state=const offsets::USER_FPU_STATE,
    ctx_rax=const offset_of!(CpuContext,rax),
    ctx_rbx=const offset_of!(CpuContext,rbx),
    ctx_rcx=const offset_of!(CpuContext,rcx),
    ctx_rdx=const offset_of!(CpuContext,rdx),
    ctx_rsi=const offset_of!(CpuContext,rsi),
    ctx_rdi=const offset_of!(CpuContext,rdi),
    ctx_rbp=const offset_of!(CpuContext,rbp),
    ctx_rsp=const offset_of!(CpuContext,rsp),
    ctx_r8=const offset_of!(CpuContext,r8),
    ctx_r9=const offset_of!(CpuContext,r9),
    ctx_r10=const offset_of!(CpuContext,r10),
    ctx_r11=const offset_of!(CpuContext,r11),
    ctx_r12=const offset_of!(CpuContext,r12),
    ctx_r13=const offset_of!(CpuContext,r13),
    ctx_r14=const offset_of!(CpuContext,r14),
    ctx_r15=const offset_of!(CpuContext,r15),
    ctx_rip=const offset_of!(CpuContext,rip),
    ctx_rflags=const offset_of!(CpuContext,rflags),
);
