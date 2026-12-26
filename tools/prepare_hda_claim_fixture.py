#!/usr/bin/env python3
"""Build a private x86 HDA terminal diagnostic ISO, not a release image.

Use the existing native kernel diagnostic and a validated x86 root archive.
No device-only test syscall or substituted audio implementation.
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

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("kernel", "archive", "limine", "output"):
        parser.add_argument("--" + arg, required=True, type=Path)
    parser.add_argument("--stream-fixture", type=Path, help="optional actual native /dev/audio fixture ELF")
    args = parser.parse_args()
    output = args.output.resolve()
    if args.output.exists() or args.output.is_symlink():
        raise FileExistsError(args.output)
    output.parent.mkdir(parents=True, exist_ok=True)
    kernel = args.kernel.read_bytes()
    validate_bytes(kernel, "x86_64")
    archive = args.archive.read_bytes()
    entries = read_archive(archive)
    if not entries:
        raise ValueError("empty diagnostic archive")
    for payload in entries.values():
        if payload.startswith(b"\x7fELF"):
            check(payload, architecture="x86_64")
    if args.stream_fixture is not None:
        name = "/app/hda_stream_fixture"
        if name in entries: raise ValueError("stream fixture path already exists")
        payload = args.stream_fixture.read_bytes()
        check(payload, architecture="x86_64")
        entries[name] = payload
        archive = pack(sorted(entries.items()))
        if read_archive(archive) != entries: raise ValueError("private fixture archive changed")
    efi = (args.limine / "BOOTX64.EFI").read_bytes()
    check_efi(efi, "x86_64")
    with tempfile.TemporaryDirectory(prefix="hda-private-", dir=output.parent) as folder:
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
interface_branding: Dunit private HDA owner test
/Dunit HDA fixture (no desktop)
    protocol: limine
    kernel_path: boot():/boot/kernel.elf
    module_path: boot():/boot/root-archive.bin
    cmdline: mode=terminal
    resolution: 1024x768x32
    kaslr: no
""")
        staged = scratch / "hda.iso"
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
    print(f"[HDA-PRIVATE] {output} SHA256={hashlib.sha256(output.read_bytes()).hexdigest()}")


if __name__ == "__main__":
    main()
