#include <dunit/arm64_freestanding.h>

/* This private fixture receives a trusted kernel-built initial stack. Check
 * the register/stack contract before dispatching to an ordinary C function. */
_Noreturn void dunit_arm64_start(uintptr_t argc, char *const *argv,
                                char *const *envp, uintptr_t initial_sp) {
    if (!initial_sp || (initial_sp & 15u) || !argc || argc > 256)
        dunit_arm64_exit(125);
    const uintptr_t *stack = (const uintptr_t *)initial_sp;
    if (stack[0] != argc || (uintptr_t)argv != initial_sp + sizeof(*stack) ||
        argv[argc] != NULL || envp != argv + argc + 1)
        dunit_arm64_exit(125);
    struct dunit_arm64_boot info = {
        .argc = (int)argc,
        .argv = argv,
        .envp = envp,
        .initial_sp = initial_sp,
    };
    dunit_arm64_exit(dunit_arm64_main(&info));
}
