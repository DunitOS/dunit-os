#!/usr/bin/env bash
set -euo pipefail
R=$(cd "$(dirname "$0")" && pwd)
OS=$(cd "$R/../../../.." && pwd)
: "${DUNIT_SYSROOT:?set exact native Dunit sysroot}" "${DUNIT_LLVM_BIN:?set LLVM 23.1.5 bin directory}" "${DUNIT_BUILTINS:?set exact native compiler-rt builtins archive}"
S=$DUNIT_SYSROOT; L=$DUNIT_LLVM_BIN; B=$DUNIT_BUILTINS
O=${OUT:-$R/out}; mkdir -p "$O/native-objects" "$O/overlay/system/libexec" "$O/overlay/app"
verify() { printf '%s  %s\n' "$1" "$2" | sha256sum -c -; }
verify eb29b923b8aa88ef19c141c26805a790a09a7e25929e4aa4237f76b35d2fcd53 "$S/lib/libc.a"
verify 510e2761d5daef95e1471638cc59062e848461755715c26cb8be0c2113fb8030 "$B"
verify 0308545329533b40dd84fa5f8b61ffcb7ef38eeecb64000a3468bf03d7b257de "$R/src/pcm_wire.h"
verify d10892ae32056785c2a39557a5a4fad2e4c8b58c4f4270b17262e9f4862ea9f3 "$R/src/pcm_wire.c"
verify b7756828d0045426dfbb89f586d943661a28f0486fde494a10ce038d3d84ce0d "$R/src/pcm_service.h"
verify c42cd5c8d54f4e123a2fe8a3856c78ec711f582306f5a997dfe8c836f6fdeac4 "$R/src/pcm_service.c"
verify 2e906742d3aa5ea525d5b04ac0ed83763c1f8fe45aa960ad7b7d7130cb56245e "$R/src/main.c"
"$L/clang" --version | grep '23.1.5'
RES=$("$L/clang" -print-resource-dir)/include; T="$O/native-objects"
flags=(--target=x86_64-unknown-dunit --no-default-config --sysroot="$S" -nostdinc -isystem "$S/include" -isystem "$RES" -D__DUNIT__=1 -fno-pic -fno-stack-protector -fno-asynchronous-unwind-tables -fno-unwind-tables -std=c11 -O2 -Wall -Wextra -Werror -pedantic -I"$R/src")
for p in src/pcm_wire.c src/pcm_service.c src/main.c tests/startup_native.c; do
  n=$(basename "$p" .c); "$L/clang" "${flags[@]}" -c "$R/$p" -o "$T/$n.o"
done
out="$O/overlay/system/libexec/wing-native-pcm-service"
"$L/ld.lld" --sysroot="$S" -m elf_x86_64 -static -z noexecstack --fatal-warnings --no-undefined -Map="$O/wing-native-pcm-service.map" -o "$out" "$S/lib/crt1.o" "$S/lib/crti.o" "$T/main.o" "$T/pcm_service.o" "$T/pcm_wire.o" --start-group "$S/lib/libc.a" "$B" --end-group "$S/lib/crtn.o"
fixture="$O/overlay/app/wing_pcm_startup_fixture"
"$L/ld.lld" --sysroot="$S" -m elf_x86_64 -static -z noexecstack --fatal-warnings --no-undefined -Map="$O/wing_pcm_startup_fixture.map" -o "$fixture" "$S/lib/crt1.o" "$S/lib/crti.o" "$T/startup_native.o" "$T/pcm_wire.o" --start-group "$S/lib/libc.a" "$B" --end-group "$S/lib/crtn.o"
python3 "$OS/tools/check_userspace_elf.py" "$out" "$fixture"
PYTHONPATH="$OS/tools/sdk" python3 - "$out" "$fixture" <<'PY'
import sys
from pathlib import Path
import dunit_cxx
for p in sys.argv[1:]:
    dunit_cxx.require_profile_image(Path(p),pie=False)
    print('Native static PHDR PASS',Path(p).name)
PY
sha256sum "$out" "$fixture"
