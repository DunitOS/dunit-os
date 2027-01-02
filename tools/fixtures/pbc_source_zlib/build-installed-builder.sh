#!/usr/bin/env bash
# Derive installed-profile paths from the exact reviewed Live zlib driver.
set -euo pipefail
: "${DUNIT_LLVM_BIN:?pinned host LLVM 23.1.5 bin}"
: "${DUNIT_SYSROOT:?matched strict Dunit SDK sysroot}"
: "${DUNIT_BUILTINS:?matched target builtins archive}"
: "${OUTPUT:?fresh absolute output dir}"
HERE=$(cd -- "$(dirname -- "$0")" && pwd)
B="$DUNIT_LLVM_BIN"; S="$DUNIT_SYSROOT"; RT="$DUNIT_BUILTINS"
printf '%s  %s\n' \
   2033aa32d783adec2a3d30a5d9229b60d9a7594ad73e19e87c3fd2b5ed21a9c2 "$B/clang" \
   6f4b80ec87e2f2aca80a90564b0cbff2e223ba95cba1c8a40f288ae4e74f6337 "$B/ld.lld" \
   4c018503f82c25b84898206260c2347ff4b5e54f61a284d550953e2e30b3a138 "$S/lib/libc.a" \
   510e2761d5daef95e1471638cc59062e848461755715c26cb8be0c2113fb8030 "$RT" | sha256sum -c -
mkdir "$OUTPUT"
python3 - "$HERE/guest.c" "$OUTPUT/guest.c" <<'PY'
from pathlib import Path
import hashlib,sys
source,target=map(Path,sys.argv[1:])
raw=source.read_bytes()
if hashlib.sha256(raw).hexdigest()!="e1bfad0cebeee0b89dee01f1b15f14e6117adee3c2929fb1778150d304fb1a57":raise ValueError("reviewed guest recipe changed")
for old,new in [
 (b'#define SRC "/zlib-src"',b'#define SRC "/tmp/zlib-src"'),
 (b'#define CLANG "/app/clang"',b'#define CLANG "/system/libexec/pbc-tools/clang"'),
 (b'#define AR "/app/llvm-ar"',b'#define AR "/system/libexec/pbc-tools/llvm-ar"'),
 (b'#define SDK "--sysroot=/clang-sdk"',b'#define SDK "--sysroot=/system/libexec/pbc-context/clang-sdk"'),
 (b'#define RES "-resource-dir=/clang-res"',b'#define RES "-resource-dir=/system/libexec/pbc-context/clang-res"'),
 (b'"PATH=/app:/system/bin"',b'"PATH=/system/libexec/pbc-tools"'),
]:
 if raw.count(old)!=1:raise ValueError("recipe relocation shape")
 raw=raw.replace(old,new)
target.write_bytes(raw)
PY
"$B/clang" --no-default-config --target=x86_64-unknown-dunit --sysroot="$S" -nostdinc \
   -isystem "$S/include" -isystem "$B/../lib/clang/23/include" -D__DUNIT__=1 \
   -fno-stack-protector -fno-pic -ffunction-sections -fdata-sections -O2 -Wall -Wextra -Werror \
   -c "$OUTPUT/guest.c" -o "$OUTPUT/guest.o"
"$B/clang" --no-default-config --target=x86_64-unknown-linux-musl --ld-path="$B/ld.lld" \
   --sysroot="$S" -nostdlib -static -Wl,-z,separate-loadable-segments,-z,noexecstack,-z,relro,-z,now,--gc-sections,--no-undefined \
   "$S/lib/crt1.o" "$S/lib/crti.o" "$OUTPUT/guest.o" -o "$OUTPUT/zlib-build-guest" \
   -Wl,--start-group "$RT" "$S/lib/libc.a" -Wl,--end-group "$S/lib/crtn.o"
sha256sum "$OUTPUT/guest.c" "$OUTPUT/zlib-build-guest"
printf '%s  %s\n' \
   edca30565a5751fa1f7145f8795b61ac75b9894078b978c3f1729c28253322a8 "$OUTPUT/guest.c" \
   95f538060f3b048479af4146bc645cbfbcaa50c4f54fdaca3120610289c99c2f "$OUTPUT/zlib-build-guest" | sha256sum -c -
