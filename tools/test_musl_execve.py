#!/usr/bin/env python3
"""Qualify the pinned musl execve/execv bridge in a disposable Minimal guest."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile

from build_installed_native_c import (
    MUSL_COMMIT, build_environment, verify_submodule, verify_sysroot,
)

ROOT = Path(__file__).resolve().parents[1]
NAME = "musl_execve_test"
PREFIX = "[MUSL-EXECVE]"
POSITIVE = (
    "failed libc calls preserve the old image and descriptors",
    "execve installed explicit argv and env on the same PID",
    "execv inherited environ on the same PID",
    "parent reaped both original PIDs and new exit statuses",
)
NEGATIVE = (
    "valid call returned ENOSYS without replacing image",
    "parent reaped the unchanged ENOSYS caller",
)


def marker_spec(unavailable):
    command = "exec /app/" + NAME + (" check-unavailable" if unavailable else "")
    stages = [f"{PREFIX} {stage}" for stage in (NEGATIVE if unavailable else POSITIVE)]
    return {
        "description": "Pinned musl execve/execv on native static single-thread exec ABI v1",
        "run": {"config": "limine_minimal.conf", "cmd": [command], "command_actions": {
            command: [{"wait_marker": s, "timeout": 35} for s in stages],
        }},
        "required": ["[TERM-007] Starting main loop", *stages,
                     f"[EXEC] /app/{NAME} returned code=0", "[PROCESS-RUN] VFS handles clean"],
        "forbidden": ["[PANIC]", "[USER-FAULT]", f"{PREFIX} FAIL"],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    parser.add_argument("--uefi", action="store_true")
    parser.add_argument("--prepare-only", action="store_true", help="build the fixture, but do not boot")
    parser.add_argument("--expect-unavailable", action="store_true",
                        help="negative control for a pinned libc/kernel without the bridge")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/musl-execve")
    args = parser.parse_args()
    workdir = args.workdir.resolve()
    if workdir.is_relative_to(Path("/dev")):
        parser.error("--workdir must not refer to a host device directory")
    env = build_environment()

    def run(*cmd):
        subprocess.run(cmd, check=True, cwd=ROOT, env=env)

    verify_submodule(ROOT, env)
    run(sys.executable, "tools/ensure_musl_sysroot.py")
    compiler = verify_sysroot(ROOT / "build/dunit-sysroot")
    workdir.mkdir(parents=True, exist_ok=True)
    folder = Path(tempfile.mkdtemp(prefix="run-", dir=workdir))
    overlay = folder / "overlay/app"
    overlay.mkdir(parents=True)
    binary = overlay / NAME
    run(str(compiler), "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-o", str(binary),
        "userspace/ctests/musl_execve.c")
    run(sys.executable, "tools/check_userspace_elf.py", str(binary))
    lines = subprocess.check_output(["nm", "--defined-only", str(binary)], env=env, text=True).splitlines()
    symbols = {parts[-1] for line in lines if (parts := line.split())}
    if not {"execv", "execve"} <= symbols:
        raise RuntimeError("the static executable does not define the musl execv/execve entry points")
    (overlay / "musl-execve-data").write_bytes(b"abcdef")
    marker_file = folder / "markers.json"
    marker_file.write_text(json.dumps(marker_spec(args.expect_unavailable), indent=2) + "\n")
    sha = hashlib.sha256(binary.read_bytes()).hexdigest()
    print(f"[MUSL-EXECVE] musl_commit={MUSL_COMMIT} fixture_sha256={sha} logs={folder}", flush=True)
    if not args.prepare_only:
        run(sys.executable, "tools/qemu_test.py", "--build", "--image-profile", "minimal",
            "--initrd-overlay", str(overlay.parent), "--config", "limine_minimal.conf",
            "--markers-file", str(marker_file), "--workdir", str(folder / "qemu"),
            "--accel", args.accel, "--cpus", "4", "--qmp-transport", "stdio",
            "--qemu-arg=-nic", "--qemu-arg=none",
            "--boot-timeout", "90", "--timeout", "180", "--cmd-timeout", "100",
            "--post-boot-delay", "2", "--settle", "2", *(["--uefi"] if args.uefi else []))


if __name__ == "__main__":
    main()
