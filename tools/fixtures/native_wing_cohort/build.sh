#!/bin/bash
# Explicit developer-only static cohort qualification. Never installs a stock
# browser launch entry, modifies a release image, or grants a dynamic role.
set -euo pipefail
: "${DUNIT_SYSROOT:?set current pinned native Dunit musl SDK}"
: "${DUNIT_PB:?set Dunit-PB checkout containing the pinned grant bootstrap helper}"
: "${OUT_DIR:?set fresh isolated output directory}"
here=$(cd -- "$(dirname -- "$0")" && pwd)
root=$(cd -- "$here/../../.." && pwd)
DUNIT_SYSROOT=$(realpath "$DUNIT_SYSROOT"); DUNIT_PB=$(realpath "$DUNIT_PB")
OUT_DIR=$(realpath -m "$OUT_DIR")
test ! -e "$OUT_DIR"; mkdir -p "$OUT_DIR/roles" "$OUT_DIR/logs"
boot_helper="$DUNIT_PB/curl/dunit_net_bootstrap.h"
printf '3896f861c53bfc4c33416a8813007e912b4db6d87f2d5549725e1d2d9c442011  %s\n' "$boot_helper" | sha256sum -c -
export CARGO_TARGET_DIR="$OUT_DIR/rust-target"
"${RUSTC:-rustc}" --edition 2021 --test -D warnings "$root/userspace/system_apps/init/src/cohort_policy.rs" -o "$OUT_DIR/policy-host-test"
"$OUT_DIR/policy-host-test" > "$OUT_DIR/logs/policy-host.log"
rustflags=(--release --target ../../../userspace/x86_64-unknown-none.json -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Z json-target-spec)
(cd "$root/userspace/system_apps/init"; "${CARGO:-cargo}" build "${rustflags[@]}" --features private-wing-cohort-fixture) > "$OUT_DIR/logs/init.log" 2>&1
cp "$CARGO_TARGET_DIR/x86_64-unknown-none/release/init" "$OUT_DIR/init.elf"
(cd "$root/userspace/system_apps/netd"; "${CARGO:-cargo}" build "${rustflags[@]}") > "$OUT_DIR/logs/netd.log" 2>&1
cp "$CARGO_TARGET_DIR/x86_64-unknown-none/release/netd" "$OUT_DIR/netd.elf"
# Compile the actual selected adapter from the current Dunit source + pinned
# musl private helper. No shared stock sysroot mutation.
S="$root/runtime/dunit-posix-sockets"
M="$root/toolchains/dunit-musl/src/network"
export CC="$root/tools/dunit-native-cc" DUNIT_HOST_CC="${DUNIT_HOST_CC:-cc}"
cc="$DUNIT_SYSROOT/bin/dunit-cc"
"$cc" -std=c11 -O2 -Wall -Wextra -Werror -I "$S/include" -I "$S/musl-header-adapter" -I "$M" -c "$S/socket.c" -o "$OUT_DIR/socket.o"
flags=(-std=c11 -O2 -Wall -Wextra -Werror -I "$S/include" -I "$DUNIT_PB/curl")
for role in ui web net; do
    case $role in ui) value=1;; web) value=2;; net) value=3;; esac
    "$cc" "${flags[@]}" -DWING_ROLE=$value "$here/cohort-fixture.c" "$OUT_DIR/socket.o" -o "$OUT_DIR/roles/wing-fixture-$role"
done
"$cc" "${flags[@]}" -DWING_ROLE=1 -DNEGATIVE "$here/cohort-fixture.c" "$OUT_DIR/socket.o" -o "$OUT_DIR/roles/wing-fixture-ui-negative"
"$cc" -dynamic -no-pie -O2 -Wall -Wextra -Werror "$here/dynamic-role-negative.c" -o "$OUT_DIR/roles/wing-fixture-net-dynamic"
python3 "$root/tools/check_userspace_elf.py" "$OUT_DIR/init.elf" "$OUT_DIR/netd.elf" "$OUT_DIR/roles/wing-fixture-ui" "$OUT_DIR/roles/wing-fixture-web" "$OUT_DIR/roles/wing-fixture-net" "$OUT_DIR/roles/wing-fixture-ui-negative"
# The dynamic executable is a denied negative input, never a granted role.
readelf -l "$OUT_DIR/roles/wing-fixture-net-dynamic" | grep -q INTERP
for mode in positive malformed absent dynamic-denial; do
    overlay="$OUT_DIR/$mode-overlay"
    mkdir -p "$overlay/app" "$overlay/system/libexec" "$overlay/system/boot-services" "$overlay/system/share/network"
    cp "$OUT_DIR/init.elf" "$overlay/app/init"
    cp "$OUT_DIR/netd.elf" "$overlay/system/libexec/netd"
    cp "$root/services/boot/netd.toml" "$overlay/system/boot-services/netd.toml"
    cp "$root/assets/network/defaults.toml" "$overlay/system/share/network/defaults.toml"
    if [[ "$mode" != absent ]]; then
        cp "$OUT_DIR/roles/wing-fixture-ui" "$OUT_DIR/roles/wing-fixture-web" "$OUT_DIR/roles/wing-fixture-net" "$overlay/system/libexec"
        cat > "$overlay/system/boot-services/native-wing-cohort.conf" <<'CATALOG'
format=1
ui="/system/libexec/wing-fixture-ui"
web="/system/libexec/wing-fixture-web"
network="/system/libexec/wing-fixture-net"
CATALOG
        if [[ "$mode" = malformed ]]; then cp "$OUT_DIR/roles/wing-fixture-ui-negative" "$overlay/system/libexec/wing-fixture-ui"; fi
        if [[ "$mode" = dynamic-denial ]]; then cp "$OUT_DIR/roles/wing-fixture-net-dynamic" "$overlay/system/libexec/wing-fixture-net"; fi
    fi
    (cd "$OUT_DIR"; find "$mode-overlay" -type f -print0 | sort -z | xargs -0 sha256sum) > "$OUT_DIR/$mode-overlay.sha256"
done
sha256sum "$DUNIT_SYSROOT/lib/libc.a" "$M/dunit_local_packet.h" "$OUT_DIR/init.elf" "$OUT_DIR/netd.elf" "$OUT_DIR/roles/"* > "$OUT_DIR/input-output.sha256"

# Separate ordinary parent, actual inherited poisoned environment and exact
# role-specific replacement. No NetRoot grant or NIC; never stock image.
(cd "$here/env-probe"; "${CARGO:-cargo}" build --locked --release --target "$root/userspace/x86_64-unknown-none.json" -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Z json-target-spec) > "$OUT_DIR/logs/env-probe.log" 2>&1
mkdir -p "$OUT_DIR/env-poison-overlay/app" "$OUT_DIR/env-poison-overlay/system/libexec"
cp "$CARGO_TARGET_DIR/x86_64-unknown-none/release/wing_env_probe" "$OUT_DIR/env-poison-overlay/app/wing-env-probe"
"$cc" "${flags[@]}" "$here/env-probe/role.c" "$OUT_DIR/socket.o" -o "$OUT_DIR/env-poison-overlay/system/libexec/wing-env-role"
python3 "$root/tools/check_userspace_elf.py" "$OUT_DIR/env-poison-overlay/app/wing-env-probe" "$OUT_DIR/env-poison-overlay/system/libexec/wing-env-role"
(cd "$OUT_DIR"; find env-poison-overlay -type f -print0 | sort -z | xargs -0 sha256sum)> "$OUT_DIR/env-poison-overlay.sha256"
