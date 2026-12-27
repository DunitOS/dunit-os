# AArch64 private freestanding C kit

A compiler-only static C startup foundation for Dunit's **private one-shot ARM EL0 witness**. Not a publicly supported application ABI, installed SDK, musl runtime or POSIX implementation. No production process scheduler is implied.

Build using the repository's generated ABI headers:
```sh
tools/sdk/arm64_freestanding/build-kit.sh /tmp/dunit-arm64-private-kit
```
Override `AARCH64_CC` and `AARCH64_AR` for another AArch64 GCC toolchain (default cross tools). The kit contains a C header, archive, startup object, linker script and exact generated native syscall/errno headers. Compiler standard headers are used without host libc. The entry validates the native register/initial-stack contract and calls the application's `dunit_arm64_main`. Build an independent example with `tools/fixtures/arm64_c_sdk/build-witness.sh`.

API surface: explicit startup context, native read/write and exit, page-rounded private anonymous RW mappings, and a bounded aligned monotonic arena. Allocation is not general malloc/free; mappings retire when the private job exits. No TLS, threads, credentials, Unix process semantics or host-libc fallback. The linker separates executable and writable segments and specifies a non-executable stack.

The kit does not change the kernel, syscall authority, permissions, normal ARM boot or user-visible SDK packaging.
