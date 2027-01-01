#!/bin/bash
# Developer-only native controls in a fresh staging directory; never install into host or SDK.
set -euo pipefail
: "${OUT:?fresh writable work directory}" "${DUNIT_SYSROOT:?}" "${DUNIT_LLVM_BIN:?}" "${DUNIT_BUILTINS:?}" "${DUNIT_PB:?}"
O=$(cd "$(dirname "$0")/../../../.." && pwd)
F=$O/tools/fixtures/native_wing_cohort; T=$OUT/roles
test ! -e "$T"; mkdir -p "$T"; T=$(realpath "$T"); OUT=$(realpath "$OUT")
S=$DUNIT_SYSROOT; L=$DUNIT_LLVM_BIN; B=$DUNIT_BUILTINS
M=$O/toolchains/dunit-musl/src/network; PB=$DUNIT_PB
test -f "$M/dunit_local_packet.h"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$OUT/rust-target"} CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2}
printf '%s  %s\n' eb29b923b8aa88ef19c141c26805a790a09a7e25929e4aa4237f76b35d2fcd53 "$S/lib/libc.a" 510e2761d5daef95e1471638cc59062e848461755715c26cb8be0c2113fb8030 "$B" 3896f861c53bfc4c33416a8813007e912b4db6d87f2d5549725e1d2d9c442011 "$PB/curl/dunit_net_bootstrap.h" |sha256sum -c -
flags=(--target=x86_64-unknown-dunit --no-default-config --sysroot="$S" -nostdinc -isystem "$S/include" -isystem "$("$L/clang" -print-resource-dir)/include" -D__DUNIT__=1 -fno-pic -fno-stack-protector -fno-asynchronous-unwind-tables -fno-unwind-tables -std=c11 -O2 -Wall -Wextra -Werror -I"$O/runtime/dunit-posix-sockets/include" -I"$O/runtime/dunit-posix-sockets/musl-header-adapter" -I"$M" -I"$PB/curl")
"$L/clang" "${flags[@]}" -c "$O/runtime/dunit-posix-sockets/socket.c" -o "$T/socket.o"
"$L/clang" "${flags[@]}" -c "$F/audio-service/src/pcm_wire.c" -o "$T/pcm_wire.o"
for mode in swap noswap; do
 extra=(); [[ "$mode" != noswap ]] || extra+=(-DSCOPED_PCM_NO_SWAP=1)
 for role in web network; do
  n=2; [[ "$role" != network ]] || n=3
  "$L/clang" "${flags[@]}" -DWING_ROLE=$n -DONE_WEB_TRANSITION=1 -DSCOPED_PCM_CONTROL=1 "${extra[@]}" -c "$F/graceful-role.c" -o "$T/$mode-$role.o"
  "$L/ld.lld" --sysroot="$S" -m elf_x86_64 -static -z noexecstack --fatal-warnings --no-undefined -Map="$T/$mode-$role.map" -o "$T/$mode-$role" "$S/lib/crt1.o" "$S/lib/crti.o" "$T/$mode-$role.o" "$T/socket.o" "$T/pcm_wire.o" --start-group "$S/lib/libc.a" "$B" --end-group "$S/lib/crtn.o"
 done
done
build() { "${CARGO:-cargo}" build --locked --release --target "$O/userspace/x86_64-unknown-none.json" -Zbuild-std=core,alloc -Zbuild-std-features=compiler-builtins-mem -Zjson-target-spec "$@"; }
for mode in swap noswap; do (cd "$F/graceful-ui"; f=one-web-transition; [[ "$mode" != noswap ]] || f=scoped-pair-no-swap; build --features "$f");cp "$CARGO_TARGET_DIR/x86_64-unknown-none/release/wing_graceful_ui_fixture" "$T/$mode-ui"; done
for a in netd gui_shbuf_peer calc dsh dufetch fsck_dunit; do
 p=$O/userspace/system_apps/$a; if [ ! -d "$p" ]; then p=$O/userspace/apps/$a; fi
 (cd "$p"; build); cp "$CARGO_TARGET_DIR/x86_64-unknown-none/release/$a" "$T/$a"
done
python3 "$O/tools/check_userspace_elf.py" "$T"/{noswap,swap}-{ui,web,network} "$T"/{netd,gui_shbuf_peer,calc,dsh,dufetch,fsck_dunit}

(cd "$O/userspace/system_apps/init"; build --features private-wing-scoped-pair-audio); cp "$CARGO_TARGET_DIR/x86_64-unknown-none/release/init" "$T/init"
(cd "$O/userspace/system_apps/gui_server"; build --features private-wing-dwm-web-replacement);cp "$CARGO_TARGET_DIR/x86_64-unknown-none/release/gui_server" "$T/dwm"
OUT="$OUT/pcm" bash "$F/audio-service/build-native.sh" --scoped-pair
cp "$OUT/pcm/overlay/system/libexec/wing-native-pcm-service" "$T/pcm-service"
python3 "$O/tools/check_userspace_elf.py" "$T/init" "$T/dwm" "$T/pcm-service"
