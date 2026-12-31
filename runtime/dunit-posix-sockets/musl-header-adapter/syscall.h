/* Compile the pinned musl private local-packet implementation unchanged.
 * It uses a raw (negative errno) syscall provider. The POSIX socket facade
 * already owns that provider; this is a build-private adapter, not an ABI. */
#ifndef DUNIT_SOCKET_MUSL_HEADER_ADAPTER_H
#define DUNIT_SOCKET_MUSL_HEADER_ADAPTER_H
#define __syscall(n,a,b,c,d,e,f) native_call((n),(uintptr_t)(a),(uintptr_t)(b),(uintptr_t)(c),(uintptr_t)(d),(uintptr_t)(e),(uintptr_t)(f))
#endif
