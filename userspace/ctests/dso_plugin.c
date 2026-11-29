extern int dep_copy_value;
int dep_next_seq(void);
int dep_init_seq(void);
int dep_compute(int x);
int *dep_copy_addr(void);
void dep_mark_plugin_fini(void);

static int plugin_init_order = 0;
static int *plugin_fini_flag = 0;
__thread int plugin_tls_state = 100;

static int plugin_relro_impl(int x)
{
    return dep_compute(x) + 1000;
}

int (*const plugin_relro_fn)(int) = plugin_relro_impl;

__attribute__((constructor))
static void plugin_ctor(void)
{
    plugin_init_order = dep_next_seq();
}

__attribute__((destructor))
static void plugin_dtor(void)
{
    dep_mark_plugin_fini();
    if (plugin_fini_flag) {
        *plugin_fini_flag = 1;
    }
}

void plugin_set_fini_flag(int *flag)
{
    plugin_fini_flag = flag;
}

void plugin_init_info(int *dep_order, int *plugin_order)
{
    *dep_order = dep_init_seq();
    *plugin_order = plugin_init_order;
}

int plugin_run(int x)
{
    return plugin_relro_fn(x);
}

int plugin_tls_add(int delta)
{
    plugin_tls_state += delta;
    return plugin_tls_state;
}

int *plugin_dep_copy_addr(void)
{
    return dep_copy_addr();
}
