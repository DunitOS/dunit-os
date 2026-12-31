#!/usr/bin/env python3
"""Exercise bounded native immutable attachment transport at viewport scale."""

import argparse
import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile

from build_installed_native_c import (
    build_environment, verify_submodule, verify_sysroot,
)
from ensure_musl_sysroot import fingerprint, native_cc_environment

ROOT = Path(__file__).resolve().parents[1]
NAME = "large_frame_transport"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    parser.add_argument("--prepare-only", action="store_true", help="build and inspect the native test ELF")
    parser.add_argument("--sysroot", type=Path, help="explicit already-built native sysroot for isolated preparation")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/large-frame-transport")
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
    app.parent.mkdir(parents=True)
    run(str(cc), "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-o", str(app),
        "userspace/ctests/large-frame-transport.c", target=True)
    run(sys.executable, "tools/check_userspace_elf.py", str(app))
    sha = hashlib.sha256(app.read_bytes()).hexdigest()
    print(f"[FRAME-IPC] fixture_sha256={sha} logs={folder}", flush=True)
    (folder / "sha256.txt").write_text(f"{sha}  app/{NAME}\n")
    if not args.prepare_only:
        firmware = ["--qemu-arg=-L", f"--qemu-arg={args.qemu_firmware.resolve()}"] if args.qemu_firmware else []
        run(sys.executable, "tools/qemu_test.py", "--build", "--image-profile", "minimal",
            "--initrd-overlay", str(overlay), "--config", "limine_minimal.conf",
            "--markers-file", "tools/large_frame_transport_markers.json", "--workdir", str(folder / "qemu"),
            "--accel", args.accel, "--qmp-transport", "stdio", "--mem", "1G",
            "--qemu-arg=-nic", "--qemu-arg=none", *firmware,
            "--boot-timeout", "180", "--timeout", "360", "--cmd-timeout", "200",
            "--post-boot-delay", "3", "--settle", "4")


if __name__ == "__main__":
    main()
