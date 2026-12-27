#!/bin/sh
# Stage a local private compiler-only C kit. Do not install a production SDK.
set -eu
[ "$#" -eq 1 ] || { echo "usage: $0 FRESH_OUTPUT" >&2; exit 2; }
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../../.." && pwd)
abi=${DUNIT_ABI_INCLUDE:-$root/abi/include}
cc=${AARCH64_CC:-aarch64-linux-gnu-gcc}
ar=${AARCH64_AR:-aarch64-linux-gnu-ar}
case "$("$cc" -dumpmachine)" in aarch64*) ;; *) echo "not an AArch64 compiler" >&2; exit 2;; esac
out=$(realpath -m "$1")
[ ! -e "$out" ] || { echo "choose a fresh output directory" >&2; exit 2; }
mkdir -p "$out/include/dunit" "$out/lib"
cp "$abi/dunit/syscall.h" "$abi/dunit/errno.h" "$here/include/dunit/arm64_freestanding.h" "$out/include/dunit/"
cp "$here/layout.ld" "$out/lib/"
inc=$("$cc" -print-file-name=include)
flags="-std=c11 -O2 -Wall -Wextra -Werror -march=armv8-a -ffreestanding -fno-stack-protector -fno-pic -fno-pie -fno-asynchronous-unwind-tables -fno-unwind-tables -ffunction-sections -fdata-sections"
"$cc" $flags -nostdinc -isystem "$inc" -I"$out/include" -c "$here/startup.c" -o "$out/startup.o"
"$cc" $flags -nostdinc -isystem "$inc" -I"$out/include" -c "$here/native.c" -o "$out/native.o"
"$cc" -march=armv8-a -c "$here/crt0.S" -o "$out/lib/crt0.o"
"$ar" rcsD "$out/lib/libdunit-arm64-private.a" "$out/startup.o" "$out/native.o"
