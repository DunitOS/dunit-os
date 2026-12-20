#!/usr/bin/env python3
"""Build a native SDK fixture and exercise in-place static exec via QEMU."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "userspace/system_apps/execve_test"


def run(*arguments):
    subprocess.run(arguments, cwd=ROOT, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    parser.add_argument("--cpus", type=int, default=4)
    parser.add_argument("--uefi", action="store_true")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/execve-v1")
    args = parser.parse_args()
    folder = args.workdir.resolve()
    target = ROOT / "userspace/x86_64-unknown-none.json"
    run(os.environ.get("CARGO", "cargo"), "build", "--release", "--locked",
        "--manifest-path", str(APP / "Cargo.toml"), "--target", str(target),
        "--target-dir", str(APP / "target"), "-Z", "build-std=core,alloc",
        "-Z", "build-std-features=compiler-builtins-mem", "-Z", "json-target-spec")
    binary = APP / "target/x86_64-unknown-none/release/execve_test"
    run(sys.executable, "tools/check_userspace_elf.py", str(binary))
    overlay = folder / "overlay/app"
    overlay.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(binary, overlay / "execve_test")
    (overlay / "execve-data").write_bytes(b"abcdef")
    dynamic = bytearray(binary.read_bytes())
    # A supported ELF header with an explicitly unsupported execve-v1 type.
    assert dynamic[:4] == b"\x7fELF" and dynamic[16:18] == b"\x02\x00"
    dynamic[16:18] = b"\x03\x00"
    (overlay / "execve-dynamic").write_bytes(dynamic)
    run(sys.executable, "tools/qemu_test.py", "--build", "--image-profile", "minimal",
        "--initrd-overlay", str(overlay.parent), "--config", "limine_minimal.conf",
        "--markers-file", "tools/m6_execve_v1_markers.json", "--workdir", str(folder / "qemu"),
        "--accel", args.accel, "--cpus", str(args.cpus), "--qmp-transport", "stdio",
        "--boot-timeout", "90", "--timeout", "180", "--cmd-timeout", "80",
        "--post-boot-delay", "2", "--settle", "2",
        *(["--uefi"] if args.uefi else []))


if __name__ == "__main__":
    main()
