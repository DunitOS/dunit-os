#!/bin/sh
set -eu
[ "$#" -eq 1 ] || { echo "usage: $0 FRESH_OUTPUT" >&2; exit 2; }
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/../../.." && pwd)
out=$(realpath -m "$1")
cc=${AARCH64_CC:-aarch64-linux-gnu-gcc}
[ ! -e "$out" ] || { echo "choose a fresh output directory" >&2; exit 2; }
mkdir -p "$out"
"$root/tools/sdk/arm64_freestanding/build-kit.sh" "$out/kit"
inc=$("$cc" -print-file-name=include)
"$cc" -std=c11 -O2 -Wall -Wextra -Werror -march=armv8-a -ffreestanding     -fno-stack-protector -fno-pic -fno-pie -fno-asynchronous-unwind-tables     -fno-unwind-tables -ffunction-sections -fdata-sections -nostdinc     -isystem "$inc" -I"$out/kit/include" -c "$here/main.c" -o "$out/main.o"
"$cc" -nostdlib -static -no-pie     -Wl,--build-id=none,-z,max-page-size=4096,--gc-sections,-T,"$out/kit/lib/layout.ld"     -o "$out/arm64_c_sdk.elf" "$out/kit/lib/crt0.o" "$out/main.o"     "$out/kit/lib/libdunit-arm64-private.a"
python3 "$here/make-job.py" "$out"
