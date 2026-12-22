.text
.globl dunit_unwind_bridge
.type dunit_unwind_bridge,@function
dunit_unwind_bridge:
    .cfi_startproc
    # Deliberately omit a frame pointer. The caller's PC is recoverable
    # through this frame using CFI for the nonstandard stack adjustment.
    subq $40, %rsp
    .cfi_adjust_cfa_offset 40
    call dunit_unwind_leaf
.globl dunit_unwind_bridge_return
.hidden dunit_unwind_bridge_return
dunit_unwind_bridge_return:
    addq $40, %rsp
    .cfi_adjust_cfa_offset -40
    ret
    .cfi_endproc
.size dunit_unwind_bridge, .-dunit_unwind_bridge

.section .note.GNU-stack,"",@progbits
