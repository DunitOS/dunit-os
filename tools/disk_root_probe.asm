; Disposable installed-root acceptance application. Its disk and archive
; variants are the same size, but print distinct markers from their ELF bytes.
; ABI numbers from kernel/src/syscall/mod.rs (legacy native syscalls).
bits 64
default rel
global _start

section .text
_start:
    ; No operands, so even a failed authorization check cannot touch a disk.
    lea rdi, [admin]
    mov esi, admin_len
    call check_diag_rejected
    lea rdi, [raw_read]
    mov esi, raw_read_len
    call check_diag_rejected

    ; Assert denial is policy, not a busy lease or absent hardware.
    mov eax, 53                 ; HandleDisplayAcquire
    call check_denied
    mov eax, 55                 ; HandleInputAcquire
    call check_denied
    lea rdi, [scratch]
    mov eax, 10                 ; GetFramebuffer
    call check_denied
    xor edi, edi
    lea rsi, [scratch]
    mov edx, 64
    mov eax, 90                 ; ReadPointerEvent
    call check_denied
    mov eax, 13                 ; GetKey (old global queue, no master)
    call check_denied
    mov eax, 66                 ; GetChar (old global queue)
    call check_denied
    mov eax, 67                 ; GetKeyEvent (old global queue)
    call check_denied
    lea rdi, [scratch]
    lea rsi, [scratch + 4]
    mov eax, 14                 ; GetMousePos
    call check_denied
    lea rdi, [scratch]
    mov eax, 60                 ; GetMouseState
    call check_denied

%ifndef CHILD
    mov eax, 15                 ; SpawnProcess (privilege inherited from parent)
    lea rdi, [child]
    mov esi, child_len
    syscall
    test eax, eax
    jle fail
    mov r12d, eax
.wait_child:
    mov edi, r12d
    mov eax, 16                 ; WaitProcess
    lea rsi, [scratch]
    syscall
    cmp rax, -11                ; EAGAIN: child has not exited yet
    jne .check_status
    mov eax, 24                 ; Yield before polling again
    syscall
    jmp .wait_child
.check_status:
    cmp eax, r12d
    jne fail
    cmp dword [scratch], 0      ; normal exit, not a fault
    jne fail
    cmp dword [scratch + 4], 0  ; child saw the same EPERM
    jne fail

    mov eax, 4                  ; Write
    mov edi, 1
    lea rsi, [marker]
    mov edx, marker_len
    syscall
    cmp eax, marker_len
    jne fail
%endif
    xor edi, edi
    jmp done
fail:
    mov edi, 1
done:
    xor eax, eax                ; Exit
    syscall
    ud2

check_diag_rejected:
    mov eax, 78                 ; TerminalDiag
    lea rdx, [scratch]
    mov r10d, 64
    ; Fall through to the same precise authorization check.
check_denied:
    syscall
    cmp rax, -1                 ; EPERM, not an input/handle/command error
    jne fail
    ret

section .rodata
admin: db "mkfs.dunit"
admin_len equ $ - admin
raw_read: db "blkread"
raw_read_len equ $ - raw_read
%ifndef CHILD
child: db "/app/root_child"
child_len equ $ - child
marker: db "[ROOT-PROBE] disk executable + unprivileged exec/spawn", 10
marker_len equ $ - marker
%endif

section .bss
align 8
scratch: resb 64
