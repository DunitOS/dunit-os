.text
.globl dunit_shared_unwind_bridge
.type dunit_shared_unwind_bridge,@function
dunit_shared_unwind_bridge:
    .cfi_startproc
    incl bridge_calls(%rip)
    # The callback lives in the PIE. Do not use a frame pointer across
    # this distinct DSO frame; its return address is described by CFI.
    subq $40, %rsp
    .cfi_adjust_cfa_offset 40
    call *%rsi
.globl dunit_shared_unwind_return
.type dunit_shared_unwind_return,@function
dunit_shared_unwind_return:
    addq $40, %rsp
    .cfi_adjust_cfa_offset -40
    ret
    .cfi_endproc
.size dunit_shared_unwind_bridge, .-dunit_shared_unwind_bridge

.globl dunit_shared_unwind_calls
.type dunit_shared_unwind_calls,@function
dunit_shared_unwind_calls:
    .cfi_startproc
    movl bridge_calls(%rip), %eax
    ret
    .cfi_endproc
.size dunit_shared_unwind_calls, .-dunit_shared_unwind_calls

.bss
.p2align 2
bridge_calls:
    .zero 4

.section .note.GNU-stack,"",@progbits
