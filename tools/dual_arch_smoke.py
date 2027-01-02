#!/usr/bin/env python3
"""Build a private dual-architecture Minimal bootstrap and run the real boot harness.

x86 BIOS/UEFI runs the Minimal utility smoke test. AArch64 UEFI verifies the
native archive handoff and early kernel milestones in arm64_boot_markers.json,
not an EL0 session or ARM installation. Use an isolated build checkout.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from dataclasses import dataclass

from boot_image_validation import extract_iso
from check_image_profile import check_iso
from image_profile import load_profile
from qemu_test import resolve_aavmf, resolve_ovmf

ROOT = Path(__file__).resolve().parents[1]
LIMINE_TAG = "v8.7.0-binary"
LIMINE_COMMIT = "aad3edd370955449717a334f0289dee10e2c5f01"
# Exact tested v8.7.0 binary inputs, including the host BIOS installer source.
LIMINE_HASHES = {
    "BOOTX64.EFI": "51ca2b20ed14bbc678a396cdfb0c1d941acbc155cabebc9bfafabe4cdae1be73",
    "BOOTAA64.EFI": "48a56e92d5edc184278d6023289f499e452b28ab37679f4795d444ea6f6b469f",
    "limine-bios.sys": "b94bd7ae8a7faf58c7c9ba727b7becfe2f5161b2c5b60096e98853aa263f5150",
    "limine-bios-cd.bin": "6eee0485702a0dc8a2df6f5e00bc6494a2a4a9d97f1dff2bdeed96e6e9f937d2",
    "limine-uefi-cd.bin": "0ea0aa408c464014a306840acc843dc564e54f602b2077852ceb34178488bd03",
    "limine.c": "bf95953c35a342d9c5b83a88a8c18933a662b6af5c00a3edc131daefe748dc47",
    "limine-bios-hdd.h": "2b58563f9f274b5abc49637f3e70d798fbe4dd03ec5974fa2733a33e320ca2b0",
}


def digest(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def verify_limine_files(directory: Path, expected: dict[str, str] = LIMINE_HASHES) -> None:
    for name, sha256 in expected.items():
        path = directory / name
        if not path.is_file() or path.is_symlink() or digest(path) != sha256:
            raise ValueError(f"Limine {LIMINE_TAG} input missing or differs: {name}")


def prepare_limine(root: Path) -> None:
    directory = root / "limine"
    if not directory.exists():
        subprocess.run(["git", "clone", "--depth=1", "--branch", LIMINE_TAG,
                        "https://github.com/Limine-Bootloader/Limine.git", str(directory)], check=True)
    if directory.is_symlink() or not directory.is_dir():
        raise ValueError("Limine must be an ordinary local checkout")
    if (directory / ".git").exists():
        revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=directory, text=True).strip()
        if revision != LIMINE_COMMIT:
            raise ValueError(f"Limine checkout is not the tested commit {LIMINE_COMMIT}")
    verify_limine_files(directory)
    # Rebuild the host executable from verified inputs, not an old cached
    # executable whose source version or host architecture is unknown.
    with tempfile.TemporaryDirectory(prefix=".host-tool-", dir=directory) as temp:
        compiled = Path(temp) / "limine"
        subprocess.run(["cc", "-O2", "-o", str(compiled), "limine.c"], cwd=directory, check=True)
        compiled.replace(directory / "limine")


@dataclass(frozen=True)
class BootCase:
    label: str
    architecture: str
    firmware: str
    cpus: int
    gic_version: int | None = None

    def command(self, root: Path, image: Path, workdir: Path) -> list[str]:
        command = [sys.executable, str(root / "tools/qemu_test.py"),
                   "--iso", str(image), "--arch", self.architecture, "--accel", "tcg",
                   "--qmp-transport", "stdio", "--workdir", str(workdir),
                   "--cpus", str(self.cpus), "--boot-timeout", "180", "--timeout", "300",
                   "--cmd-timeout", "60", "--post-boot-delay", "1", "--settle", "1",
                   "--json"]
        if self.firmware == "UEFI":
            command.append("--uefi")
        if self.architecture == "aarch64":
            images = len(load_profile("minimal", "aarch64")["apps"])
            count = images + 2
            command += ["--markers-file", str(root / "tools/arm64_boot_markers.json"),
                        "--require-marker", f"[Green Tea] DUNITRD1 archive validated; files={count}",
                        "--require-marker", f"[ARM-INITRD] shared immutable store: files={count} payload=",
                        "--require-marker", f"[ARM-MEMFS] common root backend: files={count} payload=",
                        "--require-marker", "[ARM-MEMFS] real create/write/exclusive/rename/unlink/open-description readback PASS",
                        "--require-marker", f"[ARM-VFS] shared read-only namespace: files={count} payload=",
                        "--require-marker", f"[ARM-VFS] independent cursors, read_at, retained/pinned descriptions, failed mutation+no leaks; bounded ELF files={images} PASS",
                        "--require-marker", f"[ARM-VFS-OWNER] real open descriptions={count} dup/inherit/partial rollback/transfer accounting/last close/pin lifetime PASS",
                        "--require-marker", f"[Green Tea] AArch64 archive ELF map/copy/permissions/destroy: images={images}",
                        "--require-marker", f"[Green Tea] ARM IRQ armed: GICv{self.gic_version}",
                        "--require-marker", "[Green Tea] VirtIO PCI read-only discovery: complete=2 inspected=2 total=2",
                        "--forbid-marker", "[Green Tea] VirtIO PCI unsupported:",
                        "--qemu-arg=-machine", f"--qemu-arg=gic-version={self.gic_version}"]
        else:
            command += ["--markers-file", str(root / "tools/minimal_markers.json"),
                        "--require-marker", f"[BOOT] firmware={self.firmware}",
                        "--require-marker", "[BOOT-GPT] unavailable reason=no-boot-gpt",
                        "--forbid-marker", "[BOOT-GPT] candidate",
                        "--qemu-arg=-nic", "--qemu-arg=none"]
        return command


BOOT_CASES = (BootCase("x86-bios", "x86_64", "BIOS", 1),
              BootCase("x86-uefi", "x86_64", "UEFI", 2),
              BootCase("arm64-uefi-gicv2", "aarch64", "UEFI", 1, 2),
              BootCase("arm64-uefi-gicv3", "aarch64", "UEFI", 1, 3))


def verify_result(report: dict, case: BootCase, iso: Path) -> None:
    if (report.get("ok") is not True or report.get("booted") is not True
            or report.get("markers_checked") is not True or type(report.get("exit_code")) is not int
            or report["exit_code"] != 0
            or report.get("missing_markers") != [] or report.get("forbidden_hits") != []
            or not report.get("iso") or Path(report["iso"]).resolve() != iso.resolve()):
        raise RuntimeError(f"{case.label}: no successful matching ISO marker proof")
    if case.architecture == "aarch64":
        images = len(load_profile("minimal", "aarch64")["apps"])
        count = images + 2
        lines = report.get("boot_serial", "").splitlines()
        if f"[Green Tea] DUNITRD1 archive validated; files={count}" not in lines:
            raise RuntimeError(f"{case.label}: native archive count not proved exactly")
        if f"[Green Tea] AArch64 archive ELF map/copy/permissions/destroy: images={images}" not in lines:
            raise RuntimeError(f"{case.label}: native image mapping count not proved exactly")


def boot_all(root: Path, iso: Path, evidence: Path) -> None:
    original = digest(iso)
    for case in BOOT_CASES:
        workdir = evidence / case.label
        workdir.mkdir()
        summary, harness = workdir / "result.json", workdir / "harness.log"
        with summary.open("x") as stdout, harness.open("x") as stderr:
            rc = subprocess.run(case.command(root, iso, workdir), cwd=root,
                                stdout=stdout, stderr=stderr).returncode
        if rc:
            raise RuntimeError(f"{case.label} harness failed; inspect {harness}")
        verify_result(json.loads(summary.read_text()), case, iso)
        if case.architecture == "aarch64":
            from check_arm_wait_proof import verify as verify_wait_proof
            serial=(workdir/"qemu-serial.full.log").read_text()
            (workdir/"wait-proof.txt").write_text(verify_wait_proof(serial)+"\n")
        if digest(iso) != original:
            raise RuntimeError(f"{case.label}: boot image changed")
        print(f"[DUAL-SMOKE] {case.label} PASS {original}", flush=True)


def run(args) -> None:
    root = ROOT
    out = args.out_dir.resolve()
    # Existing Makefile/installer staging is local to this checkout. Reject an
    # arbitrary output target and never delete or rewrite a prior smoke result.
    if not out.is_relative_to(root / "build") or out == root / "build":
        raise ValueError("smoke result must be a new directory below build/")
    out.mkdir(parents=True, exist_ok=False)
    x86, arm, evidence = (out / name for name in ("x86-64", "aarch64", "evidence"))
    for directory in (x86, arm, evidence):
        directory.mkdir()
    prepare_limine(root)
    if not args.reuse_build:
        source_iso = x86 / "minimal.iso"
        subprocess.run(["make", "iso", "IMAGE_PROFILE=minimal", "LIMINE_CONFIG=limine_minimal_live.conf",
                        f"ISO_PATH={source_iso.relative_to(root)}"], cwd=root, check=True)
        for target in ("kernel-aarch64-early", "userspace-aarch64-minimal"):
            subprocess.run(["make", target], cwd=root, check=True)
    else:
        source_iso = args.x86_iso.resolve()
    check_iso(source_iso, "minimal")
    # Take x86 payloads from the actual checked ISO, not the shared mutable
    # build/iso staging directory. ARM artifacts are separately compiled.
    for name in ("kernel.elf", "root-archive.bin", "installer-esp.img", "installer-bios.bin"):
        extract_iso(source_iso, f"/boot/{name}", x86 / name)
    arm_kernel = args.arm_kernel.resolve()
    arm_source = args.arm_userspace.resolve()
    if not arm_kernel.is_file() or args.arm_kernel.is_symlink():
        raise ValueError("ARM kernel must be a regular file")
    shutil.copyfile(arm_kernel, arm / "kernel.elf")
    arm_userspace = arm / "userspace"
    arm_userspace.mkdir()
    for name in load_profile("minimal", "aarch64")["apps"]:
        source = arm_source / name
        if not source.is_file() or source.is_symlink():
            raise ValueError(f"missing regular ARM utility: {name}")
        shutil.copyfile(source, arm_userspace / name)
    iso = out / "dual-bootstrap.iso"
    subprocess.run([sys.executable, str(root / "tools/build_dual_bootstrap_iso.py"),
                    "--x86-kernel", str(x86 / "kernel.elf"),
                    "--arm-kernel", str(arm / "kernel.elf"),
                    "--x86-boot-dir", str(x86), "--limine", str(root / "limine"),
                    "--arm-userspace-dir", str(arm_userspace), "--output", str(iso)],
                   cwd=root, check=True)
    (evidence / "provenance.json").write_text(json.dumps({
        "iso_sha256": digest(iso),
        "x86_source_iso_sha256": digest(source_iso),
        "x86_kernel_sha256": digest(x86 / "kernel.elf"),
        "arm_kernel_sha256": digest(arm / "kernel.elf"),
        "arm_utilities": {p.name: digest(p) for p in sorted(arm_userspace.iterdir())},
        "reused_build": args.reuse_build,
        "firmware_sha256": {label: [digest(path) for path in pair] for label, pair in
                            (("OVMF", resolve_ovmf()), ("AAVMF", resolve_aavmf()))},
        "marker_sha256": {name: digest(root / "tools" / name) for name in
                          ("minimal_markers.json", "arm64_boot_markers.json")},
        "limine_commit": LIMINE_COMMIT,
        "limine_inputs": LIMINE_HASHES,
        "source_commit": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip(),
        "source_dirty": bool(subprocess.check_output(["git", "status", "--porcelain"], cwd=root)),
        "rustc": subprocess.check_output(["rustc", "-Vv"], text=True).strip(),
        "qemu_x86": subprocess.check_output(["qemu-system-x86_64", "--version"], text=True).splitlines()[0],
        "qemu_arm": subprocess.check_output(["qemu-system-aarch64", "--version"], text=True).splitlines()[0],
        "scope": "x86 Minimal session, ARM native root archive and early kernel only"
    }, indent=2) + "\n")
    boot_all(root, iso, evidence)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out-dir", type=Path, default=ROOT / "build/dual-arch-smoke")
    parser.add_argument("--reuse-build", action="store_true", help="explicitly reuse existing validated inputs")
    parser.add_argument("--x86-iso", type=Path, default=ROOT / "build/dunit_minimal.iso")
    parser.add_argument("--arm-kernel", type=Path, default=ROOT / "build/green-tea-aarch64.elf")
    parser.add_argument("--arm-userspace", type=Path, default=ROOT / "build/architectures/aarch64/userspace")
    args = parser.parse_args()
    if not args.reuse_build and (args.x86_iso != ROOT / "build/dunit_minimal.iso"
            or args.arm_kernel != ROOT / "build/green-tea-aarch64.elf"
            or args.arm_userspace != ROOT / "build/architectures/aarch64/userspace"):
        parser.error("explicit existing input paths require --reuse-build")
    run(args)


if __name__ == "__main__":
    main()
