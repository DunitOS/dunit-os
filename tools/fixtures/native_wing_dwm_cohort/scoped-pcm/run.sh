#!/bin/bash
# Needs a fresh isolated DunitOS checkout. No external traffic or host bridge.
set -euo pipefail
: "${OUT:?fresh work directory used by build-roles.sh}"
cd "$(dirname "$0")/../../../.."; root=$PWD; here=$root/tools/fixtures/native_wing_dwm_cohort/scoped-pcm
OUT=$(realpath "$OUT"); role=$OUT/roles; ctrl=$OUT/controls
test -f build/kernel.elf; python3 tools/check_kernel_elf.py build/kernel.elf
for n in dsh dufetch calc fsck_dunit;do test -f "build/userspace/$n"; done
python3 "$here/stage.py" --roles "$role" --out "$ctrl"
for m in noswap swap;do
 p=$ctrl/$m
 make -o userspace -o build/kernel.elf iso IMAGE_PROFILE=minimal LIMINE_CONFIG=limine_dwm.conf INITRD_OVERLAY="$p/overlay" ISO_PATH="$p/controlled.iso"
 sha256sum build/kernel.elf build/initrd.img "$p/controlled.iso" > "$p/guest-image.sha256"
 fw=();if [[ -n "${DUNIT_QEMU_FIRMWARE:-}" ]];then fw=(--qemu-arg=-L --qemu-arg="$DUNIT_QEMU_FIRMWARE");fi
 python3 tools/qemu_test.py --iso "$p/controlled.iso" --workdir "$p/guest" --markers-file "$p/markers.json" --accel "${ACCEL:-tcg}" --qmp-transport stdio --cpus 2 --mem 1G --timeout 120 --boot-timeout 60 "${fw[@]}" --qemu-arg=-nic --qemu-arg=user,model=e1000,restrict=on 2>&1 | tee "$p/harness.log"
 python3 "$here/verify_guest.py" "$p" | tee "$p/verified.json"
done
