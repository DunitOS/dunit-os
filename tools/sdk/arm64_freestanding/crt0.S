/* Private Dunit AArch64 entry: x0=argc, x1=argv, x2=envp, SP 16B aligned. */
.section .text._start,"ax",%progbits
.align 2
.globl _start
.type _start,%function
_start:
    mov x3, sp
    bl dunit_arm64_start
1:  b 1b
.size _start, .-_start
.section .note.GNU-stack,"",%progbits
