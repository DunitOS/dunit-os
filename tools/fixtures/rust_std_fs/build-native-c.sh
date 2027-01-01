#!/usr/bin/env bash
# Independent native C ABI witness, pinned host compiler and native SDK.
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
"$B/clang" --no-default-config --target=x86_64-unknown-dunit --sysroot="$S" -nostdinc \
   -isystem "$S/include" -isystem "$B/../lib/clang/23/include" -D__DUNIT__=1 \
   -fno-stack-protector -fno-pic -ffunction-sections -fdata-sections -O2 -Wall -Wextra -Werror \
   -c "$HERE/native-fs-witness.c" -o "$OUTPUT/c-fs.o"
"$B/clang" --no-default-config --target=x86_64-unknown-linux-musl --ld-path="$B/ld.lld" \
   --sysroot="$S" -nostdlib -static -Wl,-z,separate-loadable-segments,-z,noexecstack,-z,relro,-z,now,--gc-sections,--no-undefined \
   "$S/lib/crt1.o" "$S/lib/crti.o" "$OUTPUT/c-fs.o" -o "$OUTPUT/native-fs-witness" \
   -Wl,--start-group "$RT" "$S/lib/libc.a" -Wl,--end-group "$S/lib/crtn.o"
printf '%s  %s\n' a82df91cbddc4b0c7a4ed87bd69d7173013268963f518b06a8e66be66eda211e "$OUTPUT/native-fs-witness" | sha256sum -c -
