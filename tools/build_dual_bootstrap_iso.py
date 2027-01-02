#!/usr/bin/env python3
"""Build a private dual-architecture bootstrap ISO, not an ARM OS installer.

With --arm-userspace-dir, package the exact validated native ARM Minimal
executables in their own DUNITRD1 archive. An early ARM kernel may not yet
execute them. Without that argument the previous ARM early-boot probe is
retained and only x86 Minimal has a root archive.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
from boot_image_validation import EFI, check_efi, extract_fat, extract_iso, verify_efi_media
from check_image_profile import check_native, read_archive, verify_entries, verify_installer
from check_kernel_elf import validate_bytes
from image_profile import load_profile
from pack_initrd import pack


def native_arm_archive(directory: Path, x86_archive: bytes) -> bytes:
    profile = load_profile("minimal", "aarch64")
    source = read_archive(x86_archive)
    # Do not label ARM's ordinary payload with the x86-only supervisor
    # catalog. The architecture-neutral asset alone is copied unchanged.
    result = {"/assets/exec-path": source["/assets/exec-path"],
              "/system/share/dunit-image.json": (json.dumps(profile, sort_keys=True) + "\n").encode()}
    for name in profile["apps"]:
        path = directory / name
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"missing regular ARM utility: {name}")
        data = path.read_bytes()
        check_native(data, "aarch64")
        result[f"/app/{name}"] = data
    verify_entries(result, "minimal", "aarch64")
    return pack(sorted(result.items()))


def build(args) -> None:
    if args.output.exists() or args.output.is_symlink():
        raise FileExistsError(args.output)
    args.output = args.output.resolve()
    # Do all architecture validation before producing any bootable image.
    x86_kernel = args.x86_kernel.read_bytes()
    arm_kernel = args.arm_kernel.read_bytes()
    validate_bytes(x86_kernel, "x86_64")
    validate_bytes(arm_kernel, "aarch64")
    x86_archive = (args.x86_boot_dir / "root-archive.bin").read_bytes()
    verify_entries(read_archive(x86_archive), "minimal", "x86_64")
    arm_archive = (native_arm_archive(args.arm_userspace_dir, x86_archive)
                   if args.arm_userspace_dir else None)
    loaders = {name: (args.limine / name).read_bytes() for name, _ in EFI.values()}
    for arch, (name, _) in EFI.items():
        check_efi(loaders[name], arch)
    with tempfile.TemporaryDirectory(prefix="dunit-dual-boot-", dir=args.output.parent) as temp:
        scratch = Path(temp)
        for arch, (name, _) in EFI.items():
            loader = extract_fat(args.limine / "limine-uefi-cd.bin", f"::/EFI/BOOT/{name}", scratch / name)
            check_efi(loader, arch)
            if loader != loaders[name]:
                raise ValueError(f"embedded EFI differs: {name}")
        tree = scratch / "iso"
        for directory in ("boot/limine", "boot/x86-64", "boot/aarch64", "EFI/BOOT"):
            (tree / directory).mkdir(parents=True, exist_ok=True)
        for name in ("limine-bios.sys", "limine-bios-cd.bin", "limine-uefi-cd.bin"):
            shutil.copyfile(args.limine / name, tree / "boot/limine" / name)
        for name, _ in EFI.values():
            (tree / "EFI/BOOT" / name).write_bytes(loaders[name])
        (tree / "boot/x86-64/kernel.elf").write_bytes(x86_kernel)
        (tree / "boot/aarch64/kernel.elf").write_bytes(arm_kernel)
        (tree / "boot/x86-64/root-archive.bin").write_bytes(x86_archive)
        for name in ("installer-esp.img", "installer-bios.bin"):
            shutil.copyfile(args.x86_boot_dir / name, tree / "boot/x86-64" / name)
        verify_installer(tree / "boot/x86-64/installer-esp.img", x86_archive,
                         x86_kernel, loaders["BOOTX64.EFI"], "x86_64", scratch)
        archive_arch = "x86-64"
        archive_marker = ""
        if arm_archive is not None:
            (tree / "boot/aarch64/root-archive.bin").write_bytes(arm_archive)
            archive_arch = "${ARCH}"
            archive_marker = "\n    module_cmdline: dunit-root-archive"
        # The x86 installer remains available to the x86 guest; the ARM
        # bootstrap ignores installer modules. No ARM installer is packaged.
        # This is not a production universal image until ARM EL0 and storage
        # are qualified and the installer is explicitly architecture-aware.
        (tree / "boot/limine/limine.conf").write_text(f"""timeout: 0
interface_branding: Green Tea Dual-Arch Bootstrap TEST
/Green Tea native architecture bootstrap
    protocol: limine
    kernel_path: boot():/boot/${{ARCH}}/kernel.elf
    module_path: boot():/boot/{archive_arch}/root-archive.bin{archive_marker}
    module_path: boot():/boot/x86-64/installer-esp.img
    module_path: boot():/boot/x86-64/installer-bios.bin
    cmdline: mode=terminal
    resolution: 1024x768x32
    kaslr: no
""")
        digest = lambda data: hashlib.sha256(data).hexdigest()
        manifest = {"purpose": "private bootstrap; ARM execution and installation not qualified",
                    "kernel": {"x86-64": digest(x86_kernel),
                               "aarch64": digest(arm_kernel)},
                    "root_archive": {"x86-64": digest(x86_archive),
                                     "aarch64": digest(arm_archive) if arm_archive else None}}
        (tree / "README.txt").write_text(__doc__ + "\n" + json.dumps(manifest, indent=2) + "\n")
        staged = scratch / "dual.iso"
        subprocess.run(["xorriso", "-as", "mkisofs", "-b", "boot/limine/limine-bios-cd.bin",
                        "-no-emul-boot", "-boot-load-size", "4", "-boot-info-table", "--efi-boot",
                        "boot/limine/limine-uefi-cd.bin", "-efi-boot-part", "--efi-boot-image",
                        "--protective-msdos-label", str(tree), "-o", str(staged)], check=True)
        subprocess.run([str((args.limine / "limine").resolve()), "bios-install", str(staged)], check=True)
        verify_efi_media(staged, scratch, ("x86_64", "aarch64"))
        # Verify exact archived payloads from finalized ISO, not just staging.
        for arch, expected in (("x86-64", x86_archive), ("aarch64", arm_archive)):
            if expected is not None and extract_iso(staged, f"/boot/{arch}/root-archive.bin",
                                                    scratch / f"readback-{arch}") != expected:
                raise ValueError(f"{arch} archive differs after ISO construction")
        for arch, expected in (("x86-64", x86_kernel), ("aarch64", arm_kernel)):
            if extract_iso(staged, f"/boot/{arch}/kernel.elf", scratch / f"kernel-{arch}") != expected:
                raise ValueError(f"{arch} kernel differs after ISO construction")
        # No overwrite: preserve any concurrently created target.
        args.output.hardlink_to(staged)
    print(f"[DUAL-BOOTSTRAP] {args.output} SHA256={digest(args.output.read_bytes())}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("x86-kernel", "arm-kernel", "x86-boot-dir", "limine", "output"):
        parser.add_argument("--"+name, required=True, type=Path)
    parser.add_argument("--arm-userspace-dir", type=Path)
    build(parser.parse_args())


if __name__ == "__main__":
    main()
