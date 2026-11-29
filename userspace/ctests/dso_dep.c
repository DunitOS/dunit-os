#include <unistd.h>

static int dep_seq = 0;
static int dep_init_order = 0;
static int dep_fini_count = 0;
static int dep_fini_expected_plugin = 0;
static int dep_fini_plugin_ran = 0;

int dep_copy_value = 77;
__thread int dep_tls_counter = 10;

static int dep_relro_target(int x)
{
    return x * 3 + 1;
}

int (*const dep_relro_fn)(int) = dep_relro_target;

__attribute__((constructor))
static void dep_ctor(void)
{
    dep_init_order = ++dep_seq;
}

__attribute__((destructor))
static void dep_dtor(void)
{
    dep_fini_count++;
    if (dep_fini_expected_plugin && dep_fini_plugin_ran) {
        const char msg[] = "[LDSO] .fini_array order PASS\n";
        (void)write(1, msg, sizeof msg - 1);
    }
}

void dep_expect_plugin_fini(void)
{
    dep_fini_expected_plugin = 1;
}

void dep_mark_plugin_fini(void)
{
    dep_fini_plugin_ran = 1;
}

int dep_next_seq(void)
{
    return ++dep_seq;
}

int dep_init_seq(void)
{
    return dep_init_order;
}

int dep_compute(int x)
{
    return dep_relro_fn(x) + dep_copy_value;
}

int dep_tls_bump(int delta)
{
    dep_tls_counter += delta;
    return dep_tls_counter;
}

int *dep_copy_addr(void)
{
    return &dep_copy_value;
}

int dep_fini_seen(void)
{
    return dep_fini_count;
}
