#!/bin/bash
# Explicit isolated developer-only DWM status negatives. No ordinary service
# is removed from any installed image: the focused Minimal overlays construct
# exact stock prerequisites, stock-conflict retains the actual GUI manifest.
set -euo pipefail
: "${DUNIT_SYSROOT:?actual pinned stock native SDK}"
: "${DUNIT_POSIX_PIC:?actual independently qualified PIC facade system prefix}"
: "${INIT_ELF:?actual native corrected feature PID1 ELF}"
: "${INIT_SHA256:?exact native corrected feature PID1 digest}"
: "${PRIOR_ROLES:?actual previous verified native peer-core role ELFs}"
: "${STOCK_NET_OVERLAY:?actual prior verified stock netd overlay}"
: "${OUT_DIR:?new isolated directory}"
here=$(cd -- "$(dirname -- "$0")" && pwd)
root=$(cd -- "$here/../../.." && pwd)
S=$(realpath "$DUNIT_SYSROOT"); A=$(realpath "$DUNIT_POSIX_PIC"); I=$(realpath "$INIT_ELF"); R=$(realpath "$PRIOR_ROLES"); B=$(realpath "$STOCK_NET_OVERLAY"); O=$(realpath -m "$OUT_DIR")
test ! -e "$O";mkdir -p "$O/roles"
require(){ printf '%s  %s\n' "$1" "$2"|sha256sum -c -; }
require "$INIT_SHA256" "$I"
require eb29b923b8aa88ef19c141c26805a790a09a7e25929e4aa4237f76b35d2fcd53 "$S/lib/libc.a"
require d084a83b287e9150adede7ef4a42ea5063c04cdd9c07194d5adccaaf2a6155a5 "$A/lib/libdunit_posix_sockets.a"
require 470170ca7882cb31eb63775994136c231009fb01a3b01a3427a16245487fb938 "$A/include/dunit/posix-sockets.h"
require 7d7e8bb643f453af28391ad4f8806b0d42c4e888096c0fe8baff19e0081da58a "$R/wing-fixture-ui"
require e2b568055c136295c3688ae31ab9b13225b16a5b628c943a05b30279e23265a0 "$R/wing-fixture-web"
require 4a9e0f076777210f507c195c602f73e5600424a10322b1f895f9004814e1d9f5 "$R/wing-fixture-net"
require 76aecdc64e9530d1fcabfa927886b60ace181e834c59da5a471d1d789b74f022 "$B/system/libexec/netd"
require a1caf9c20fbe6809173a8272f29789ffe558ecd97b0c2d83f8835cd419635a32 "$B/system/boot-services/netd.toml"
require cb825b92919aacbd5eef19442662d3a87967670a285df96090482d9e3e394cb5 "$B/system/share/network/defaults.toml"
export CC="$root/tools/dunit-native-cc" DUNIT_HOST_CC="${DUNIT_HOST_CC:-gcc}"
for mode in 1 2;do
    "$S/bin/dunit-cc" -std=c11 -O2 -Wall -Wextra -Werror -I "$A/include" -DDWM_NEGATIVE_MODE=$mode "$here/dwm-report-negative.c" "$A/lib/libdunit_posix_sockets.a" -o "$O/roles/wing-native-dwm-mode-$mode"
done
python3 "$root/tools/check_userspace_elf.py" "$I" "$R/wing-fixture-ui" "$R/wing-fixture-web" "$R/wing-fixture-net" "$O/roles/wing-native-dwm-mode-1" "$O/roles/wing-native-dwm-mode-2"
base(){ local dst=$1;mkdir -p "$dst/app" "$dst/system/libexec" "$dst/system/boot-services" "$dst/system/share/network";cp "$I" "$dst/app/init";cp "$B/system/libexec/netd" "$dst/system/libexec/netd";cp "$B/system/boot-services/netd.toml" "$dst/system/boot-services/netd.toml";cp "$B/system/share/network/defaults.toml" "$dst/system/share/network/defaults.toml"; }
new_catalog(){ local dst=$1 mode=$2;cp "$O/roles/wing-native-dwm-mode-$mode" "$dst/system/libexec/wing-native-dwm";cp "$R/wing-fixture-ui" "$dst/system/libexec/wing-native-ui";cp "$R/wing-fixture-web" "$dst/system/libexec/wing-native-web";cp "$R/wing-fixture-net" "$dst/system/libexec/wing-native-network";cat > "$dst/system/boot-services/native-wing-dwm-cohort.conf" <<'CATALOG'
format=1
dwm="/system/libexec/wing-native-dwm"
ui="/system/libexec/wing-native-ui"
web="/system/libexec/wing-native-web"
network="/system/libexec/wing-native-network"
CATALOG
}
old_catalog(){ local dst=$1;cp "$R/wing-fixture-ui" "$R/wing-fixture-web" "$R/wing-fixture-net" "$dst/system/libexec/";cat > "$dst/system/boot-services/native-wing-cohort.conf" <<'CATALOG'
format=1
ui="/system/libexec/wing-fixture-ui"
web="/system/libexec/wing-fixture-web"
network="/system/libexec/wing-fixture-net"
CATALOG
}
for run in wrong-ready late-ready both-catalogs absent old-catalog;do
    overlay="$O/$run-overlay";base "$overlay"
    case $run in wrong-ready)new_catalog "$overlay" 1;;late-ready)new_catalog "$overlay" 2;;both-catalogs)new_catalog "$overlay" 1;old_catalog "$overlay";;old-catalog)old_catalog "$overlay";;esac
    test ! -e "$overlay/system/services/gui-server.toml"
    if [[ $run == old-catalog ]];then cp "$here/../native_wing_cohort/positive-markers.json" "$O/$run-markers.json";else cp "$here/$run-markers.json" "$O/";fi
    (cd "$overlay";find . -type f -print0|sort -z|xargs -0 sha256sum)>"$O/$run-overlay.sha256"
done
if [[ -n ${STOCK_GUI_OVERLAY:-} ]];then
    G=$(realpath "$STOCK_GUI_OVERLAY");overlay="$O/stock-conflict-overlay";base "$overlay";new_catalog "$overlay" 1
    python3 - "$here/stock-gui-inputs.json" "$G" "$overlay" <<'PY'
import hashlib,json,shutil,sys
from pathlib import Path
m=json.loads(Path(sys.argv[1]).read_text());g,d=map(Path,sys.argv[2:]);
for rel,expected in m.items():
    p=g/rel
    if not p.is_file() or hashlib.sha256(p.read_bytes()).hexdigest()!=expected:raise SystemExit(f"stock GUI input mismatch: {rel}")
    (d/rel).parent.mkdir(parents=True,exist_ok=True);shutil.copy2(p,d/rel)
PY
    cp "$here/stock-conflict-markers.json" "$O/"
    (cd "$overlay";find . -type f -print0|sort -z|xargs -0 sha256sum)>"$O/stock-conflict-overlay.sha256"
fi
printf 'Exact isolated DWM report/control developer overlays staged; no positive compositor or release claim.\n'
