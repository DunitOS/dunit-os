#!/usr/bin/env python3
"""Build a private x86 network-owner test ISO, not a desktop/release image.

Uses the actual native supervisor, existing netd fixture and its existing
boot-catalog manifest. No compositor, new rights, or device-only test syscall.
"""

import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile

from boot_image_validation import check_efi, verify_efi_media, extract_iso
from check_kernel_elf import validate_bytes
from check_userspace_elf import check
from check_image_profile import read_archive
from pack_initrd import pack

ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("kernel", "init", "fixture", "limine", "output"):
        parser.add_argument("--" + arg, required=True, type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    if args.output.exists() or args.output.is_symlink():
        raise FileExistsError(args.output)
    output.parent.mkdir(parents=True, exist_ok=True)
    kernel = args.kernel.read_bytes()
    validate_bytes(kernel, "x86_64")
    init, fixture = args.init.read_bytes(), args.fixture.read_bytes()
    check(init, architecture="x86_64")
    check(fixture, architecture="x86_64")
    efi = (args.limine / "BOOTX64.EFI").read_bytes()
    check_efi(efi, "x86_64")
    entries = {
        "/app/init": init,
        "/system/libexec/netd_fixture": fixture,
        "/system/boot-services/netd.toml": (ROOT / "tests/fixtures/net-live/system/boot-services/netd.toml").read_bytes(),
    }
    archive = pack(sorted(entries.items()))
    if read_archive(archive) != entries:
        raise ValueError("unexpected private archive contents")
    with tempfile.TemporaryDirectory(prefix="net-virtio-private-", dir=output.parent) as folder:
        scratch = Path(folder)
        tree = scratch / "tree"
        (tree / "boot/limine").mkdir(parents=True)
        (tree / "EFI/BOOT").mkdir(parents=True)
        for name in ("limine-bios.sys", "limine-bios-cd.bin", "limine-uefi-cd.bin"):
            shutil.copyfile(args.limine / name, tree / "boot/limine" / name)
        (tree / "EFI/BOOT/BOOTX64.EFI").write_bytes(efi)
        (tree / "boot/kernel.elf").write_bytes(kernel)
        (tree / "boot/root-archive.bin").write_bytes(archive)
        (tree / "boot/limine/limine.conf").write_text("""timeout: 0
interface_branding: Dunit private network owner test
/Dunit network fixture (no desktop)
    protocol: limine
    kernel_path: boot():/boot/kernel.elf
    module_path: boot():/boot/root-archive.bin
    resolution: 1024x768x32
    kaslr: no
""")
        staged = scratch / "network.iso"
        subprocess.run(["xorriso", "-as", "mkisofs", "-b", "boot/limine/limine-bios-cd.bin",
                        "-no-emul-boot", "-boot-load-size", "4", "-boot-info-table", "--efi-boot",
                        "boot/limine/limine-uefi-cd.bin", "-efi-boot-part", "--efi-boot-image",
                        "--protective-msdos-label", str(tree), "-o", str(staged)], check=True)
        subprocess.run([str((args.limine / "limine").resolve()), "bios-install", str(staged)], check=True)
        if verify_efi_media(staged, scratch, ("x86_64",))["x86_64"] != efi:
            raise ValueError("built EFI loader differs")
        for source, payload in (("/boot/kernel.elf", kernel), ("/boot/root-archive.bin", archive)):
            if extract_iso(staged, source, scratch / Path(source).name) != payload:
                raise ValueError(f"private media payload changed: {source}")
        output.hardlink_to(staged)
    print(f"[NET-PRIVATE] {output} SHA256={hashlib.sha256(output.read_bytes()).hexdigest()}")


if __name__ == "__main__":
    main()
