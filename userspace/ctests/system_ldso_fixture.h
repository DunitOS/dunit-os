#ifndef DUNIT_SYSTEM_LDSO_FIXTURE_H
#define DUNIT_SYSTEM_LDSO_FIXTURE_H

#define SYSTEM_LDSO_ARG "--system"
#define SYSTEM_LDSO_BIN "/apps/native-c/bin"
#define SYSTEM_LDSO_LIB "/system/lib"
#define SYSTEM_LDSO_PIE SYSTEM_LDSO_BIN "/musl_ldso"
#define SYSTEM_LDSO_EXEC SYSTEM_LDSO_BIN "/musl_ldso_nopie"
#define SYSTEM_LDSO_INTERP SYSTEM_LDSO_LIB "/ld-musl-x86_64.so.1"
#define SYSTEM_LDSO_LIBC SYSTEM_LDSO_LIB "/libc.so"
#define SYSTEM_LDSO_DEP SYSTEM_LDSO_LIB "/libdunit_test_dep.so"
#define SYSTEM_LDSO_PLUGIN SYSTEM_LDSO_LIB "/libdunit_test_plugin.so"

#endif
