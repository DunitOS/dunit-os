#!/usr/bin/env bash
# Cross-bootstrap the fixed ordinary C recipe driver, not any bzip2 object.
set -euo pipefail
: "${DUNIT_LLVM_BIN:?pinned host LLVM 23.1.5 bin}"
: "${DUNIT_SYSROOT:?matched strict Dunit SDK sysroot}"
: "${DUNIT_BUILTINS:?matched target builtins archive}"
: "${OUTPUT:?absolute fresh output directory}"
HERE=$(cd -- "$(dirname -- "$0")" && pwd)
B="$DUNIT_LLVM_BIN"; S="$DUNIT_SYSROOT"; RT="$DUNIT_BUILTINS"
mkdir -p "$OUTPUT"
test ! -e "$OUTPUT/compact.o" && test ! -e "$OUTPUT/builder-compact"
"$B/clang" --no-default-config --target=x86_64-unknown-dunit --sysroot="$S" -nostdinc \
  -isystem "$S/include" -isystem "$B/../lib/clang/23/include" \
  -D__DUNIT__=1 -DPBC_SEALED_TOOLCHAIN -DPBC_INSTALLED_SOURCE \
  -fno-stack-protector -fno-pic -ffunction-sections -fdata-sections -O2 -Wall -Wextra -Werror \
  -c "$HERE/guest.c" -o "$OUTPUT/compact.o"
"$B/clang" --no-default-config --target=x86_64-unknown-linux-musl --ld-path="$B/ld.lld" \
  --sysroot="$S" -nostdlib -static -Wl,-z,separate-loadable-segments,-z,noexecstack,-z,relro,-z,now,--gc-sections,--no-undefined \
  "$S/lib/crt1.o" "$S/lib/crti.o" "$OUTPUT/compact.o" -o "$OUTPUT/builder-compact" \
  -Wl,--start-group "$RT" "$S/lib/libc.a" -Wl,--end-group "$S/lib/crtn.o"
# Exact tested recipe driver. Keep this identity distinct from both historical
# Live builders; their pins and paths remain unchanged.
printf '%s  %s\n' 4def21cbb9cd6fc6a5619d160e3495e9293159a1fb8bbc5d9483029eb0fc9612 "$OUTPUT/builder-compact" | sha256sum -c -
