#!/usr/bin/env bash
set -euo pipefail
F=$(cd -- "$(dirname -- "$0")" && pwd)
ROOT=$(cd "$F/../../.." && pwd)
: "${DUNIT_RUST_TOOLCHAIN:?absolute pinned Rust toolchain directory required}"
: "${DUNIT_MUSL_SYSROOT:?absolute Dunit musl SDK directory required}"
: "${DUNIT_THREADS_OUTPUT:?fresh absolute output directory required}"
T=$(realpath "$DUNIT_RUST_TOOLCHAIN")
S=$(realpath "$DUNIT_MUSL_SYSROOT")
O="$DUNIT_THREADS_OUTPUT"
[[ "$O" = /* && ! -e "$O" ]] || { echo 'Output must be a fresh absolute path' >&2; exit 2; }
mkdir -p "$O/overlay/app"
export PATH="$T/bin:$PATH" RUSTC="$T/bin/rustc" CARGO_HOME="$O/cargo-home" CARGO_TARGET_DIR="$O/target"
"$T/bin/rustc" -Vv > "$O/rustc-version.txt"
"$T/bin/cargo" -Vv > "$O/cargo-version.txt"
grep -Fxq 'commit-hash: 6f5af70d544a37fcfaffeca6e18b7dd13ba9deaf' "$O/rustc-version.txt"
grep -Fxq 'commit-hash: 09f5d233d6a3eca7f7eeae6b6d637bf81bc3c00d' "$O/cargo-version.txt"
"$T/bin/rustc" -Zunstable-options --target "$F/x86_64-unknown-dunit.json" --print cfg > "$O/target-cfg.txt"
grep -Fxq 'target_os="dunit"' "$O/target-cfg.txt"
! grep -Eq '^target_family="unix"|^target_os="linux"' "$O/target-cfg.txt"
VENDOR="$T/lib/rustlib/src/rust/library/vendor"
[[ -d "$VENDOR" ]] || { echo 'Pinned rust-src and offline vendor bundle required' >&2; exit 2; }
"$T/bin/cargo" --offline --config 'source.crates-io.replace-with="rust-vendor"' --config "source.rust-vendor.directory=\"$VENDOR\"" -Zbuild-std=core -Zjson-target-spec build --locked --release --manifest-path "$F/Cargo.toml" --target "$F/x86_64-unknown-dunit.json" > "$O/cargo-build.log" 2>&1
ARCHIVE="$O/target/x86_64-unknown-dunit/release/librust_dunit_std_threads.a"
CC="$S/bin/x86_64-dunit-cc"
"$CC" -std=c11 -O2 -Wall -Wextra -Werror -c "$F/main.c" -o "$O/main.o"
"$CC" -Wl,-z,noexecstack,--gc-sections,-Map,"$O/link.map" "$O/main.o" "$ARCHIVE" -o "$O/overlay/app/rust_std_threads"
python3 "$ROOT/tools/check_userspace_elf.py" "$O/overlay/app/rust_std_threads" > "$O/elf-check.txt"
sha256sum "$F"/{Cargo.lock,Cargo.toml,x86_64-unknown-dunit.json,src/lib.rs,main.c,build-witness.sh,make-upstream-overlay.py} "$F/upstream/library/std/src/sys/"{pal/dunit_threads.rs,thread/dunit.rs,thread_local/key/dunit.rs} "$F/../rust_std_pal/upstream/library/std/src/sys/pal/dunit_abi.rs" "$T/bin/"{rustc,cargo} "$ARCHIVE" "$O/overlay/app/rust_std_threads" "$S/lib/"{libc.a,crt1.o,crti.o,crtn.o} > "$O/sha256.txt"
