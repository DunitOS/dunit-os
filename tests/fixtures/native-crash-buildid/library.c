__attribute__((noinline, visibility("default")))
_Noreturn void dunit_crash_dso_point(void)
{
    __builtin_trap();
}
