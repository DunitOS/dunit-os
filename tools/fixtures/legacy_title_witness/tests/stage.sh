#!/bin/bash
# Stage a disposable offline GUI test using ordinary manifest and exact existing
# native test base. No production config/package changes. Use live stage3 WM
# built with related-surface support, not a feature-disabled legacy binary.
set -euo pipefail
: "${DUNIT_OS_ROOT:?DunitOS checkout}"
: "${DUNIT_NATIVE_BASE:?native OS build with build/userspace and limine/limine}"
: "${DUNIT_FIXTURE_OVERLAY:?existing ordinary desktop fixture overlay}"
: "${DUNIT_FIXTURE_ISO_TREE:?existing bootable desktop ISO tree}"
: "${DUNIT_OLD_FIXTURE:?old ordinary fixture application ID in local overlay}"
: "${DUNIT_STAGE3_WM:?path to separately built upcoming live stage3 gui_server}"
[[ "${DUNIT_OLD_FIXTURE}" =~ ^[a-z][a-z0-9_-]{0,63}$ ]]
[ "$#" -eq 1 ]
here=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
out=$(realpath -m "$1")
[ ! -e "$out" ]
[ -z "$(find "$DUNIT_FIXTURE_OVERLAY" -type l -print -quit)" ]
mkdir "$out"
cp -a "$DUNIT_FIXTURE_OVERLAY" "$out/overlay"
cp -a "$DUNIT_FIXTURE_ISO_TREE" "$out/iso"
o="$out/overlay"
rm "$o/app/$DUNIT_OLD_FIXTURE"
rm -r "$o/system/share/dunit/apps/$DUNIT_OLD_FIXTURE"
install -m755 "$DUNIT_STAGE3_WM" "$o/app/gui_server"
install -m755 "$here/target/x86_64-unknown-none/release/legacy_title_witness" "$o/app/"
mkdir "$o/system/share/dunit/apps/legacy_title_witness"
cp "$here/dunit.toml" "$o/system/share/dunit/apps/legacy_title_witness/"
python3 - "$o" "$DUNIT_OLD_FIXTURE" <<'PY'
from pathlib import Path
import sys
o=Path(sys.argv[1]); old=sys.argv[2];new="legacy_title_witness"
for rel in ("assets/dwm/default.toml","system/share/dwm/default.toml"):
    p=o/rel; text=p.read_text()
    if old not in text:raise RuntimeError("expected old test app not found")
    p.write_text(text.replace(old,new).replace("Screen Information Witness","Legacy Title Manifest"))
PY
PYTHONPATH="$DUNIT_OS_ROOT/tools" python3 - "$o" "$DUNIT_OS_ROOT/abi/rights.abi" <<'PY'
from pathlib import Path
from dunit_manifest import load_manifest
import sys
o=Path(sys.argv[1]); id="legacy_title_witness"
print(load_manifest(o/"system/share/dunit/apps"/id/"dunit.toml",[id],Path(sys.argv[2])))
PY
python3 "$DUNIT_OS_ROOT/tools/pack_initrd.py" --profile minimal --userspace-dir "$DUNIT_NATIVE_BASE/build/userspace" --assets-dir "$DUNIT_OS_ROOT/assets" --config limine_dwm.conf --overlay-dir "$o" --out "$out/iso/boot/root-archive.bin"
xorriso -as mkisofs -b boot/limine/limine-bios-cd.bin -no-emul-boot -boot-load-size 4 -boot-info-table --efi-boot boot/limine/limine-uefi-cd.bin -efi-boot-part --efi-boot-image --protective-msdos-label "$out/iso" -o "$out/test.iso"
"$DUNIT_NATIVE_BASE/limine/limine" bios-install "$out/test.iso"
sha256sum "$out/iso/boot/kernel.elf" "$o/app/gui_server" "$o/app/legacy_title_witness" "$out/test.iso"
