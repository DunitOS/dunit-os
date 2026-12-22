# Standalone SDK

The distribution contains the native Rust CLI/TUI/GUI source SDK, its transitive
local crates, actual registry crate sources, target specification, ABI manifests,
application templates and the prepared Dunit musl sysroot. It includes the generated
C headers and `libdunit_ui.a`. No Rust toolchain, kernel, OS image, QEMU or competing
VM runner is bundled. The Rust SDK remains `no_std + alloc`.

Python 3.11+, rustup nightly and rust-src are host prerequisites. The producer's
rust-src `library/Cargo.lock` hash is recorded in `sdk-layout.json`; use the same
nightly sources for reproducible offline `build-std=core,alloc` builds. The SDK
vendors application lockfile dependencies and cached dependencies from that
rust-src lockfile. It also ships the real Cargo registry index/cache snapshot: the
Rust build-std resolver needs metadata for optional std workspace dependencies,
even when compiling only core and alloc. It does not claim arbitrary nightly versions are compatible.
C builds require a host C compiler and binutils; the relocated wrapper selects
its own sysroot. The existing static C profile and its unsupported operations
remain unchanged.

## Produce and install

Prepare the normal C sysroot and generated C SDK through the repository workflow
before packaging. Packaging never rebuilds it or accesses the network. The
producer must already have the registry archives named by the SDK lockfiles in
Cargo's cache; missing archives or checksum mismatches are errors.

```sh
python3 tools/sdk/bundle.py create /tmp/dunit-sdk.tar.gz \
  --sysroot build/dunit-sysroot --cargo-home "$HOME/.cargo" \
  --rust-source "$HOME/.rustup/toolchains/nightly-x86_64-unknown-linux-gnu/lib/rustlib/src/rust/library"
python3 tools/sdk/bundle.py install /tmp/dunit-sdk.tar.gz /opt/dunit-sdk
python3 /opt/dunit-sdk/tools/sdk/bundle.py verify /opt/dunit-sdk
```

Use a writable install destination. Both archive output and installation refuse
an existing destination. Identical input contents and executable bits produce
identical tar.gz bytes: entries are sorted and timestamps, owners and gzip header
metadata are normalized. Installation validates paths, rejects duplicate names,
links, devices, special permissions and oversized archives, and verifies all
file hashes, sizes, modes and the exact file set before publishing the directory.
A failed extraction leaves the destination absent and removes its temporary tree.
The manifest detects corruption; it does not authenticate a publisher. Obtain the
archive and its expected digest through a trusted distribution channel.

The bundle retains registry packages' actual license files and musl's COPYRIGHT.
Dunit project source currently has no declared project license. The bundle records
that fact and does not infer permission to redistribute it or invent a license.

## External applications

```sh
export PATH="/opt/dunit-sdk/tools:$HOME/.cargo/bin:$PATH"
cargo dunit new /tmp/hello
cd /tmp/hello
cargo dunit build
```

`new --kind tui` and `new --kind gui` use the same native SDK and templates as
checkout mode. Generated Cargo manifests use an explicit relative path to the
installed SDK's `runtime/dunit` crate. Its transitive SDK dependencies already
use relative paths. The generated workflow needs no global Cargo patch, including
during build-std resolution. Install the SDK at any prefix before creating an app;
projects never reference the producer checkout.

`cargo dunit` forces offline resolution. Registry metadata and archives are copied
into the external project's `target/.dunit-cargo-home`; extraction and Cargo writes
occur there, preserving the installed SDK's integrity. An existing external
CARGO_HOME is not needed. Direct `cargo build` does not supply the SDK's target or
`build-std` flags; use `cargo dunit build`.

Cargo resolves relative dependency paths from the project's manifest directory.
Moving the SDK and project together while preserving their relative locations
keeps those paths valid. Moving either independently requires updating the
project's `dunit.path` and PATH as appropriate. Existing project manifests are never
rewritten automatically. Manually version-declared SDK dependencies remain
supported through invocation-time patches for their requested SDK entry crates,
including package renames. Cargo may report those patches as unused while
resolving its separate build-std workspace; the generated path-based workflow
avoids that unrelated patch scope.

For C applications:

```sh
/opt/dunit-sdk/sysroot/bin/x86_64-dunit-cc app.c -ldunit_ui -o app
python3 /opt/dunit-sdk/tools/dunit_sdk.py \
  --sysroot /opt/dunit-sdk/sysroot --output /tmp/dunit-cross
```

CMake/Meson/config.site files contain the selected installed sysroot path and must
be regenerated after a move. Producer-specific cross files are excluded from the
bundle; the portable static profile remains available.
New bundles also omit the producer-local `sysroot/bin/musl-gcc` and
`sysroot/lib/musl-gcc.specs`: these upstream build helpers contain absolute
producer paths and are not installed SDK entry points. Use
`sysroot/bin/x86_64-dunit-cc` instead. This does not change the prepared sysroot
or how existing SDK archives are installed and verified.

### C++20 bootstrap

Use Clang and LLD 23.1.5 with the installed Dunit musl sysroot. The driver finds
both tools alongside `clang++` in `PATH`, or accepts their directory with
`--llvm-bin`. Use `--trace` to inspect include and link inputs.

```sh
python3 /opt/dunit-sdk/tools/sdk/dunit_cxx.py --sysroot /opt/dunit-sdk/sysroot \
  -o app app.cpp
python3 /opt/dunit-sdk/tools/sdk/dunit_cxx.py --sysroot /opt/dunit-sdk/sysroot \
  --pie -o app-pie app.cpp
```

The static ELF uses the musl C runtime. PIE linking requires `Scrt1.o` and
`libc.so` in the sysroot. The PIE uses `/system/lib/ld-musl-x86_64.so.1` from
the full or DWM image. The bootstrap supports C++20 language features over the
musl C headers and libraries.
The platform roadmap tracks libc++, exceptions and RTTI.
[Guest fixture](../../userspace/ctests/cpp20_bootstrap.cpp) ·
[C++ roadmap](../../DUNIT_OS_PLATFORM_ROADMAP.md#p02-c20--c23-cross-toolchain-x86_64-dunit)

### Opt-in split C++20 builds

On Linux x86_64, use the official [LLVM 23.1.5 release](https://github.com/llvm/llvm-project/releases/tag/llvmorg-23.1.5)
archive; it is not bundled or fetched by the SDK. Verify the archive using
its release verification instructions and pass the extracted `bin` directory
containing both pinned tools as `--llvm-bin`. The opt-in profile checks the
exact reported version token, not archive authenticity.

Generate one profile per desired link mode in a writable directory **outside**
the installed SDK. Do not write into a sealed SDK, even if it is writable:
its manifest verifies the exact file set. A writable sibling directory works
when the SDK and profile can move together. This does not rewrite CMake, Meson,
Autoconf or the default C profile:

```sh
CXX_PROFILE_DIR="$(dirname -- "$SDK")/cxx-profiles"
for mode in static pie; do
  python3 "$SDK/tools/dunit_sdk.py" --sysroot "$SDK/sysroot" \
    --output "$CXX_PROFILE_DIR" --cxx-bootstrap "$mode"
done
```

Move the containing directory to preserve the profile's relative sysroot
path, or regenerate if you move the SDK and profiles independently. The consumer
checks selected sysroot crt, libc and header identities, not the provenance of
the entire SDK. Regenerate after a sysroot change. PIE also requires the matching
native musl loader. The C++ consumer takes one source for `-c`, or explicit
objects and ordinary archives with `--link-only`. Build each object for the same
selected mode: the profile cannot infer build flags from arbitrary object files.
This is not a general compiler flag passthrough. Only the application's explicit
inputs and the selected SDK's crt/libc are linked:

```sh
cxx() {
  python3 "$SDK/tools/sdk/dunit_cxx.py" \
    --profile "$CXX_PROFILE_DIR/cxx-bootstrap-static.json" \
    --llvm-bin "$LLVM_BIN" --trace "$@"
}
cxx -c main.cpp -o main.o
cxx --link-only main.o libproject.a -o app
```

The split link step checks Dunit's program-header table rules before replacing
its output. LLD 23.1.5 can report an oversized `PT_PHDR` after dropping an
empty writable segment when linking a PIE with no mutable data outside RELRO.
Dunit rejects that ELF. The driver reports it without modifying an existing
output; this bootstrap does not currently support every minimal PIE layout.
Neither the kernel loader nor the legacy one-shot invocation is changed.

The checked-in [external Make project](../../tests/fixtures/cpp20-sdk-project)
uses these entry points for the static and PIE executables. It checks that C++
can observe C's initialized writable state, zero-initialized state and writes
through the mixed-language archive. To qualify a real SDK, generate both
profiles, move the SDK and profile directory together to a
new prefix, and copy the fixture into a clean project directory outside the
SDK and source checkout. Set `SDK` and `CXX_PROFILE_DIR` to the relocated paths:

```sh
for mode in static pie; do
  make MODE="$mode" SDK="$SDK" CXX_PROFILE_DIR="$CXX_PROFILE_DIR" LLVM_BIN="$LLVM_BIN"
done
```

If you regenerate a profile or change the LLVM installation, use a fresh
project build or run the same `make ... clean` for that mode in a separate
invocation before rebuilding. Inspect the compiler/link traces for only the
relocated SDK and project inputs. Run `tools/check_userspace_elf.py` on
`build/static/cpp20_sdk` and with `--allow-dynamic` on `build/pie/cpp20_sdk`.
Check the PIE with `readelf -lWd`: it must have RELRO, exactly the Dunit musl
interpreter above, only `libc.so` in `DT_NEEDED`, and no `RPATH` or `RUNPATH`.
Copy the two ELFs to `app/cpp20_sdk_static` and `app/cpp20_sdk_pie` under a
separate overlay. On a developer checkout, run:

```sh
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file tools/cpp20_sdk_profile_markers.json --initrd-overlay "$OVERLAY"
```

Keep the existing native C loader lane alongside this fixture.

`python3 tools/test_cpp20_sdk_profile_host.py` exercises the CLI, external Make
project and generated CMake/Meson launchers with fake tools. It does not
qualify native ELF executables.

### CMake for the C++20 bootstrap

The same [fixture](../../tests/fixtures/cpp20-sdk-project/CMakeLists.txt) also
builds with CMake and Ninja. Use the installed SDK's generator, a prepared
musl sysroot and the pinned LLVM installation from above. In place of
`--cxx-bootstrap`, select `--cxx-cmake` to generate the JSON profile **and**
the matching C/C++ compiler launchers and CMake toolchain. This opt-in path
does not change the default C, Meson or Autoconf files.

```sh
export DUNIT_LLVM_BIN="$LLVM_BIN"
for mode in static pie; do
  python3 "$SDK/tools/dunit_sdk.py" --sysroot "$SDK/sysroot" \
    --output "$CXX_PROFILE_DIR" --cxx-cmake "$mode"
done

# These profiles and the SDK can move together before configuration.
# From a copy of the fixture outside the SDK:
for mode in static pie; do
  cmake -G Ninja -S . -B "build/cmake-$mode" \
    -DCMAKE_TOOLCHAIN_FILE="$CXX_PROFILE_DIR/toolchain-cxx-$mode.cmake" \
    -DCMAKE_BUILD_TYPE=Release
  cmake --build "build/cmake-$mode" --verbose
done
```

Use absolute paths to the installed SDK, LLVM and profile directory. CMake
detects the real compilers. Configure probes build static archives without
running target programs. The C wrapper uses the SDK's native C driver
(set `DUNIT_HOST_CC` to select its host C compiler); the C++ wrapper uses the
same Clang/LLD profile as the split Make build. The mixed archive and executable
use target object files and musl, not host C++ headers or libraries. To qualify
the results in Dunit, use the ELF and guest checks above on
`build/cmake-{static,pie}/cpp20_sdk`. Reconfigure in a fresh build directory
after relocating or regenerating the SDK or toolchain.

This is a bootstrap adapter, not general Clang flag passthrough. It supports
project-local quoted headers, musl headers, include directories in the active
build tree, definitions, common optimization and warning options, dependency
files, ordinary static archives and executable links. External include/library
search paths, response files, C++ shared-library links and modules are outside
this profile. The C++ standard libraries, exceptions, RTTI and unwinding are
still separate roadmap work.

### Meson for the C++20 bootstrap

Use Meson 1.3 or later and the Ninja backend with the same prepared SDK and
LLVM version as above. The opt-in Meson cross files can coexist with the
CMake toolchains and share their mode-specific profiles and compilers. They
do not modify the default C-only Meson cross file.

```sh
export DUNIT_LLVM_BIN="$LLVM_BIN"
for mode in static pie; do
  python3 "$SDK/tools/dunit_sdk.py" --sysroot "$SDK/sysroot" \
    --output "$CXX_PROFILE_DIR" --cxx-meson "$mode"
done

# Move the SDK and cross-file directory together if relocating the kit.
# Set CXX_PROFILE_DIR to its new absolute path and build an external fixture copy:
for mode in static pie; do
  meson setup --cross-file "$CXX_PROFILE_DIR/meson-cxx-$mode.cross" \
    --buildtype=release "build/meson-$mode"
  meson compile -v -C "build/meson-$mode"
done
```

[The fixture](../../tests/fixtures/cpp20-sdk-project/meson.build) builds a mixed
C/C++ archive and C++ executable. Meson identifies the target as Dunit (some
versions warn that it is an unknown system), detects real compiler and linker
versions, and compiles its cross sanity probes without running target programs.
The Meson archive launcher converts the backend's thin-archive creation to a
regular archive containing its object files. Use the existing ELF and Dunit
QEMU checks above with `build/meson-{static,pie}/cpp20_sdk`. The same
bootstrap limits apply; this is not support for arbitrary Meson C++ projects.
Use a fresh Meson build directory after moving or regenerating the kit.

## Native execution

```sh
export DUNIT_OS_CHECKOUT=/path/to/compatible/dunit-os
cargo dunit run
cargo dunit test
```

Standalone run/test requires this explicit setting and checks the checkout has
the existing harness, kernel manifest and Makefile and matching public ABI
manifests before building. It reports the delegated harness path. Application
compilation uses the standalone SDK; staging, image construction, kernel build,
locking and guest execution use the configured checkout's existing workflow and
`tools/qemu_test.py`. That checkout must be compatible with the bundled runtime;
ABI manifest equality alone cannot prove full implementation compatibility.
Run/test cannot boot independently of a complete OS checkout. Checkout mode
continues to use its original local dependencies and native harness.

Host regression checks:

```sh
python3 tools/test_dunit_cli.py
python3 tools/test_sdk_bundle.py
```

Release acceptance additionally builds external CLI/TUI/GUI projects with an empty
external Cargo home after relocating the installed SDK, checks all resolved local
package paths belong to the installed SDK or the application, and exercises a
native fixture through the configured checkout. Compilation does not establish
runtime correctness.

## Recorded acceptance

The [follow-up receipts](../verification/multitrack-progress-2026-11-17.json)
record offline relocated CLI/TUI/GUI builds, native CLI and static C filesystem/UI
checks, and GUI run plus 200 real frame commits through the delegated harness.
The original 32 MiB PMM growth budget remains unchanged. Initial desktop resources
are prepared before client bootstrap, and initial slot presentation precedes
FRAME_DONE. Aggregate diagnostics reduced measured 200-frame PMM growth from
34,062,336 to 856,064 bytes on the TCG runner; this fixes startup ordering and is
not a hardware rendering-speed benchmark.
