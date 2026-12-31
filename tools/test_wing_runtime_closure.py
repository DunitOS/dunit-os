#!/usr/bin/env python3
"""Developer-only live/legacy-installed native dummy-path regression witness.

Run only when the shared DunitOS build directory is idle. No real library or
loader, boot authority, kernel policy, host bridge or network grant is changed.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile

from check_image_profile import read_archive
from check_userspace_elf import check
from install_disk import SECTOR_SIZE, archive_entries, format_dunitfs, partition_ranges
from test_installed_disk_root import FAT_INITRD, digest as partition_digest

ROOT = Path(__file__).resolve().parents[1]
SOURCE = "userspace/ctests/wing_mutability_probe.c"
APP = "/app/wing_mutability_probe"
LIB_DUMMY = "/system/lib/wing-mutability-fixture.bin"
SEALED_DUMMY = "/system/libexec/wing-mutability-fixture.bin"
DUMMY = b"dummy-original\n"
ELF_SHA256 = "0a2e1907419773af3aeb21b57680db30b9a30f5187b45f53d68e93c24b03e6a6"
SOURCE_SHA256 = "2f6a8429e3ade9c0545fc8bbf15bd660458203d03273a4627a67a2195e7cce98"
DUMMY_SHA256 = "7494755bd82bfc6eefc880482a81adf312b615dd252a36b51a0c34c01e40dc3e"
PINS = {
    "lib/libc.a": "eb29b923b8aa88ef19c141c26805a790a09a7e25929e4aa4237f76b35d2fcd53",
    "lib/libdunit_posix_sockets.a": "759ae3e8a2b958db21e04bd577f5b227bf339ec0703cf63402fc77075548fd72",
    "lib/crt1.o": "0bf7d10e84d9503a9790717c993f6b0a3da8e664c4b95afe1ac8b1c80288f9a1",
    "lib/crti.o": "00741e79ec4076ba78d36f47ad34875a22d744bd587dcdf2dc40ecd898211826",
    "lib/crtn.o": "8ed7acba3a8365b6a7290bf6d3e220185c538961dbb1118e170d7699789d832d",
    "include/dunit/syscall.h": "1027d9dea622b04c09ec1808d46b591739860cbd644fbd20174deecd8587835a",
}
COMPILER_PINS = {
    "clang": "2033aa32d783adec2a3d30a5d9229b60d9a7594ad73e19e87c3fd2b5ed21a9c2",
    "ld.lld": "6f4b80ec87e2f2aca80a90564b0cbff2e223ba95cba1c8a40f288ae4e74f6337",
}
BUILTINS_SHA256 = "510e2761d5daef95e1471638cc59062e848461755715c26cb8be0c2113fb8030"
MARKERS = {
    "live": ("wing_runtime_closure_live_markers.json", "cebab82dd9251b2873488bde8c515867b9eb59964aca26651250424675bbcde4"),
    "installed": ("wing_runtime_closure_installed_markers.json", "6c5bce5c51c83d24d1e0d082e6e42802ec38888e73eea72ff09468641e34bf48"),
}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def checked_sha(path, expected):
    actual = sha(path)
    require(actual == expected, f"unexpected SHA256 for {path.name}: {actual}")
    return actual


def run(*command, env=None):
    print(shlex.join(map(str, command)), flush=True)
    subprocess.run(command, cwd=ROOT, env=env, check=True)


def build_probe(args, work):
    source = ROOT / SOURCE
    checked_sha(source, SOURCE_SHA256)
    elf = work / Path(APP).name
    if args.fixture_elf is not None:
        checked_sha(args.fixture_elf, ELF_SHA256)
        shutil.copyfile(args.fixture_elf, elf)
    else:
        sysroot, compiler, builtins = (path.resolve(strict=True) for path in
                                       (args.sysroot, args.llvm_bin, args.builtins))
        for name, value in PINS.items():
            checked_sha(sysroot / name, value)
        for name, value in COMPILER_PINS.items():
            checked_sha(compiler / name, value)
        checked_sha(builtins, BUILTINS_SHA256)
        env = os.environ.copy()
        for key in ("CPATH", "C_INCLUDE_PATH", "CPLUS_INCLUDE_PATH", "OBJC_INCLUDE_PATH", "LIBRARY_PATH"):
            env.pop(key, None)
        resource = Path(subprocess.check_output([compiler / "clang", "-print-resource-dir"], env=env, text=True).strip())
        obj = work / "wing_mutability_probe.o"
        run(compiler / "clang", "--target=x86_64-unknown-dunit", "--no-default-config",
            f"--sysroot={sysroot}", "-nostdinc", "-D__DUNIT__=1", "-D_GNU_SOURCE",
            "-fno-stack-protector", "-fno-pic", "-isystem", sysroot / "include",
            "-isystem", resource / "include", "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror",
            "-c", source, "-o", obj, env=env)
        lib = sysroot / "lib"
        run(compiler / "ld.lld", f"--sysroot={sysroot}", "-m", "elf_x86_64", "-static",
            "-z", "noexecstack", lib / "crt1.o", lib / "crti.o", obj, "--start-group",
            lib / "libdunit_posix_sockets.a", lib / "libc.a", builtins, "--end-group",
            lib / "crtn.o", "-o", elf, env=env)
    checked_sha(elf, ELF_SHA256)
    stats = check(elf.read_bytes())
    require(elf.stat().st_size == 64272, "fixture ELF size changed")
    print(f"[CLOSURE] exact static target ELF: {ELF_SHA256} {stats}", flush=True)
    return elf


def prepare(work, elf):
    require(hashlib.sha256(DUMMY).hexdigest() == DUMMY_SHA256, "dummy bytes changed")
    paths = {APP: elf.read_bytes(), LIB_DUMMY: DUMMY, SEALED_DUMMY: DUMMY}
    overlay = work / "live-overlay"
    for guest, data in paths.items():
        output = overlay / guest.removeprefix("/")
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_bytes(data)
    for mode, (name, value) in MARKERS.items():
        original = ROOT / "tools" / name
        checked_sha(original, value)
        target = work / f"{mode}-markers.json"
        shutil.copyfile(original, target)
        json.loads(target.read_text())
    return overlay, paths


def harness(args, work, mode, *boot):
    firmware = []
    if args.firmware_dir is not None:
        firmware = ["--qemu-arg=-L", f"--qemu-arg={args.firmware_dir.resolve(strict=True)}"]
    run(sys.executable, ROOT / "tools/qemu_test.py", *boot,
        "--markers-file", work / f"{mode}-markers.json",
        "--accel", args.accel, "--qmp-transport", "stdio", "--cpus", "2",
        "--qemu-arg=-nic", "--qemu-arg=none", *firmware,
        "--mem", "1G", "--boot-timeout", "180", "--timeout", "420", "--cmd-timeout", "120",
        "--post-boot-delay", "3", "--settle", "4", "--require-marker", "[PROCESS-RUN] VFS handles clean",
        "--workdir", work / mode)


def run_live(args, work, overlay, expected):
    harness(args, work, "live", "--build", "--image-profile", "minimal", "--config", "limine_minimal.conf",
            "--initrd-overlay", overlay)
    # The official harness takes the developer ISO produced by Makefile, not a
    # release image. Retain the same image and read its actual embedded bytes.
    iso = work / "developer-live.iso"
    shutil.copyfile(ROOT / "build/microkernel.iso", iso)
    archive = work / "live-root-archive.bin"
    run("xorriso", "-osirrox", "on", "-indev", iso, "-extract", "/boot/root-archive.bin", archive)
    entries = read_archive(archive.read_bytes())
    require(all(entries.get(name) == data for name, data in expected.items()),
            "live ISO does not embed the exact probe and two disposable dummy files")
    print(f"[CLOSURE] live ISO {sha(iso)}: exact probe and dummy payloads", flush=True)


def regular_image(path):
    require(not path.is_symlink() and stat.S_ISREG(path.lstat().st_mode) and
            not path.resolve().is_relative_to(Path("/dev")), "not a disposable regular image")


def run_installed(args, work, expected):
    disk = work / "installed-fixture.img"
    require(not disk.exists() and not disk.is_symlink() and
            not disk.resolve().is_relative_to(Path("/dev")), "refuse existing/device disk target")
    # The stock install test helper formats a new named regular disk, not a
    # real drive. Stock --no-build installer repacks common build/initrd.img.
    run(sys.executable, ROOT / "tools/install_disk.py", disk, "--profile", "minimal", "--disk-root",
        "--no-build", "--yes-i-know-this-erases-the-disk")
    regular_image(disk)
    parts = partition_ranges(disk)
    require(set(parts) == {1, 2, 3}, "expected ESP, System and Data partitions")
    esp = f"{disk}@@{parts[1][0] * SECTOR_SIZE}"
    archive = work / "stock-installed-archive.img"
    run("mcopy", "-i", esp, FAT_INITRD, archive)
    entries = archive_entries(archive)
    require(not set(entries).intersection(expected), "stock recovery unexpectedly contains fixture paths")
    # Seed ONLY the probe and library dummy into System. No libexec/catalog or
    # init role, no actual runtime libraries, and no changes to fallback ESP.
    entries.update({name: expected[name] for name in (APP, LIB_DUMMY)})
    format_dunitfs(disk, *parts[2], entries)
    regular_image(disk)
    before = sha(disk)
    system_before = partition_digest(disk, parts[2]).hex()
    (work / "installed-before.json").write_text(json.dumps({
        "whole_disk_sha256": before, "system_sha256": system_before, "geometry": parts,
        "stock_recovery_sha256": sha(archive),
    }, indent=2) + "\n")
    try:
        harness(args, work, "installed", "--disk", disk, "--disk-bus", "ahci")
    finally:
        regular_image(disk)
        after = sha(disk)
        system_after = partition_digest(disk, parts[2]).hex()
        require(partition_ranges(disk) == parts, "installed partition geometry changed")
        require(after == before and system_after == system_before,
                f"installed image bytes changed: whole disk {before} -> {after}, System {system_before} -> {system_after}")
        print(f"[CLOSURE] installed whole disk unchanged SHA256={after}; System unchanged SHA256={system_after}", flush=True)
    print("[CLOSURE] legacy installed read-only System: actual harness and digest checks PASS", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fixture-elf", type=Path, help="exact previously verified 64272-byte ELF; digest is mandatory")
    parser.add_argument("--llvm-bin", type=Path, help="exact LLVM 23.1.5 bin directory")
    parser.add_argument("--sysroot", type=Path, help="exact qualified native Dunit sysroot including actual POSIX socket facade")
    parser.add_argument("--builtins", type=Path, help="exact native compiler-rt builtins archive")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/wing-runtime-closure")
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    parser.add_argument("--firmware-dir", type=Path, help="optional QEMU firmware directory passed to -L")
    parser.add_argument("--prepare-only", action="store_true", help="host build/verify and overlay only; no QEMU or shared build")
    args = parser.parse_args()
    sdk = (args.llvm_bin, args.sysroot, args.builtins)
    if not ((args.fixture_elf is not None and not any(sdk)) or
            (args.fixture_elf is None and all(sdk))):
        parser.error("choose exact --fixture-elf OR all --llvm-bin/--sysroot/--builtins inputs")
    # Check before creating anything; a symlink ancestor into /dev is also
    # rejected, including a not-yet-existing final path.
    workdir = args.workdir.expanduser().absolute()
    base = workdir.resolve()
    if workdir.is_symlink() or base.is_relative_to(Path("/dev")):
        parser.error("workdir must be a regular directory, not /dev or symlink")
    if args.firmware_dir is not None and not args.firmware_dir.is_dir():
        parser.error("firmware directory does not exist")
    base.mkdir(parents=True, exist_ok=True)
    require(base.is_dir(), "workdir must be a regular directory")
    work = Path(tempfile.mkdtemp(prefix="run-", dir=base))
    print(f"[CLOSURE] test-only artifacts/logs: {work}", flush=True)
    elf = build_probe(args, work)
    overlay, payload = prepare(work, elf)
    if args.prepare_only:
        print("[CLOSURE] host exact ELF/overlay verified; guest not run", flush=True)
        return 0
    run_live(args, work, overlay, payload)
    run_installed(args, work, payload)
    print("[CLOSURE] live dummy mutable, sealed dummy and mounted installed System read-only; no browser qualification", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
