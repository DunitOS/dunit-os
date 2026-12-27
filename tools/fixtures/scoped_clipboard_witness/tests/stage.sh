#!/bin/bash
set -euo pipefail
: "${DUNIT_OS_ROOT:?}"
: "${DUNIT_NATIVE_BASE:?}"
: "${DUNIT_FIXTURE_BASE:?}"
: "${DUNIT_CLIPBOARD_WM:?}"
: "${DUNIT_OLD_FIXTURE:?}"
[[ "${DUNIT_OLD_FIXTURE}" =~ ^[a-z][a-z0-9_-]{0,63}$ ]]
here=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
out=$(realpath -m "$1");[ ! -e "$out" ];mkdir "$out"
cp -a "$DUNIT_FIXTURE_BASE/overlay" "$out/overlay"
cp -a "$DUNIT_FIXTURE_BASE/iso" "$out/iso"
o="$out/overlay"
rm "$o/app/$DUNIT_OLD_FIXTURE"
rm -r "$o/system/share/dunit/apps/$DUNIT_OLD_FIXTURE"
install -m755 "$DUNIT_CLIPBOARD_WM" "$o/app/gui_server"
for role in source target;do
    id="scoped_clipboard_$role"
    install -m755 "$here/target/x86_64-unknown-none/release/scoped_clipboard_witness" "$o/app/$id"
    mkdir "$o/system/share/dunit/apps/$id";cp "$here/$role.toml" "$o/system/share/dunit/apps/$id/dunit.toml"
done
python3 - "$o" "$DUNIT_OLD_FIXTURE" <<'PY'
from pathlib import Path
import sys
o=Path(sys.argv[1]);old=sys.argv[2]
for rel in ("assets/dwm/default.toml","system/share/dwm/default.toml"):
    p=o/rel;s=p.read_text()
    assert f'entries = ["{old}"]' in s
    s=s.replace(f"[application.{old}]", "[application.scoped_clipboard_source]")
    s=s.replace(f'entries = ["{old}"]','entries = ["scoped_clipboard_source", "scoped_clipboard_target"]')
    p.write_text(s)
PY
python3 "$DUNIT_OS_ROOT/tools/pack_initrd.py" --profile minimal --userspace-dir "$DUNIT_NATIVE_BASE/build/userspace" --assets-dir "$DUNIT_OS_ROOT/assets" --config limine_dwm.conf --overlay-dir "$o" --out "$out/iso/boot/root-archive.bin"
xorriso -as mkisofs -b boot/limine/limine-bios-cd.bin -no-emul-boot -boot-load-size 4 -boot-info-table --efi-boot boot/limine/limine-uefi-cd.bin -efi-boot-part --efi-boot-image --protective-msdos-label "$out/iso" -o "$out/test.iso"
"$DUNIT_NATIVE_BASE/limine/limine" bios-install "$out/test.iso"
sha256sum "$o/app/gui_server" "$o/app/scoped_clipboard_source" "$o/app/scoped_clipboard_target" "$out/test.iso"
