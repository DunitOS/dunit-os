#!/usr/bin/env python3
"""Bound the native dynamic loader's read-only DSO path above 16 MiB."""

import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from build_installed_native_c import (
    build_environment, verify_submodule, verify_sysroot,
)
from ensure_musl_sysroot import fingerprint, native_cc_environment

ROOT = Path(__file__).resolve().parents[1]
NAME = "large_dso_probe"
DSO = "libdunit_large_probe.so"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    parser.add_argument("--prepare-only", action="store_true", help="build and inspect the native ELF inputs")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/large-dso")
    parser.add_argument("--sysroot", type=Path, help="explicit already-built native sysroot for isolated preparation")
    parser.add_argument("--qemu-firmware", type=Path, help="optional QEMU firmware search directory")
    args = parser.parse_args()
    workdir = args.workdir.resolve()
    if workdir.is_relative_to(Path("/dev")):
        parser.error("--workdir must not refer to a host device directory")
    env = build_environment()
    verify_submodule(ROOT, env)

    def run(*cmd, target=False):
        subprocess.run(cmd, check=True, cwd=ROOT, env=native_cc_environment(env) if target else env)

    sysroot = args.sysroot.resolve() if args.sysroot else ROOT / "build/dunit-sysroot"
    if not args.sysroot:
        run(sys.executable, "tools/ensure_musl_sysroot.py")
    cc = verify_sysroot(sysroot)
    stamp = sysroot / ".dunit-source-fingerprint"
    expected = fingerprint(ROOT / "toolchains/dunit-musl", native=True)
    if not stamp.is_file() or stamp.read_text().strip() != expected:
        raise RuntimeError("the selected sysroot does not have the current native musl producer fingerprint")
    for header in (ROOT / "abi/include").rglob("*.h"):
        relative = header.relative_to(ROOT / "abi/include")
        if (sysroot / "include" / relative).read_bytes() != header.read_bytes():
            raise RuntimeError(f"the selected sysroot has stale native ABI header: {relative}")
    workdir.mkdir(parents=True, exist_ok=True)
    folder = Path(tempfile.mkdtemp(prefix="run-", dir=workdir))
    overlay = folder / "overlay"
    app = overlay / "app" / NAME
    shared = overlay / "system/lib" / DSO
    app.parent.mkdir(parents=True)
    shared.parent.mkdir(parents=True)
    common = [str(cc), "-O2", "-Wall", "-Wextra", "-Werror"]
    run(*common, "-shared", f"-Wl,-soname,{DSO}", "-Wl,-z,relro,-z,now,-z,noexecstack",
        "-o", str(shared), "userspace/ctests/large_dso_payload.c", target=True)
    run(*common, "-dynamic", "-Wl,-z,relro,-z,now,-z,noexecstack", "-Wl,--hash-style=gnu",
        "-o", str(app), "userspace/ctests/large_dso_probe.c", target=True)
    if not shared.stat().st_size > 16 * 1024 * 1024:
        raise RuntimeError("actual DSO is not larger than the MemFS write ceiling")
    for name in ("libc.so", "ld-musl-x86_64.so.1"):
        shutil.copyfile(sysroot / "lib" / name, shared.parent / name)
    loader = shared.parent / "ld-musl-x86_64.so.1"
    libc = shared.parent / "libc.so"
    if loader.read_bytes() != libc.read_bytes():
        raise RuntimeError("the selected native libc and interpreter do not match")
    run(sys.executable, "tools/check_userspace_elf.py", "--allow-dynamic", str(app), str(shared))
    with (folder / "sha256.txt").open("w") as receipt:
        for path in (app, shared, libc, loader):
            value = hashlib.sha256(path.read_bytes()).hexdigest()
            receipt.write(f"{value} {path.relative_to(overlay)}\n")
            print(f"[LARGE-DSO] {path.relative_to(overlay)} bytes={path.stat().st_size} sha256={value}", flush=True)
    if not args.prepare_only:
        firmware = ["--qemu-arg=-L", f"--qemu-arg={args.qemu_firmware.resolve()}"] if args.qemu_firmware else []
        run(sys.executable, "tools/qemu_test.py", "--build", "--image-profile", "minimal",
            "--initrd-overlay", str(overlay), "--config", "limine_minimal.conf",
            "--markers-file", "tools/large_dso_markers.json", "--workdir", str(folder / "qemu"),
            "--mem", "1G", "--accel", args.accel, "--qmp-transport", "stdio",
            "--qemu-arg=-nic", "--qemu-arg=none", *firmware,
            "--boot-timeout", "180", "--timeout", "300", "--cmd-timeout", "100",
            "--post-boot-delay", "3", "--settle", "4")


if __name__ == "__main__":
    main()
