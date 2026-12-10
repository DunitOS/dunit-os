#!/usr/bin/env python3
"""Run the exact Lua executable retained from a published DWM release."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile

from check_image_profile import read_archive
from check_userspace_elf import check as check_elf
from m6_suite import ROOT
from qemu_test import DEFAULT_READY_MARKER


LUA_SOURCE = "/system/bin/lua"
LUA_TARGET = "/compat/release-lua"
PROBE_PATH = "/compat/release-static.lua"
PROBE = """\
local path = "/tmp/release-static.txt"
local expected = "Dunit ABI v0"
local output = assert(io.open(path, "wb"))
assert(output:write(expected))
assert(output:close())
local input = assert(io.open(path, "rb"))
assert(input:read("*a") == expected)
assert(input:close())
assert(os.remove(path))
print("[RELEASE-ABI] previous Lua file I/O PASS")
"""


def release_lua(iso: Path, sha256: str, archive: str) -> bytes:
    with iso.open("rb") as image:
        actual = hashlib.file_digest(image, "sha256").hexdigest()
    if actual != sha256.lower():
        raise ValueError(f"release ISO SHA-256 mismatch: got {actual}")

    with tempfile.TemporaryDirectory(prefix="release-initrd-") as scratch:
        initrd = Path(scratch) / "initrd.img"
        subprocess.run([
            "xorriso", "-osirrox", "on", "-indev", str(iso),
            "-extract", archive, str(initrd),
        ], check=True)
        binary = read_archive(initrd.read_bytes())[LUA_SOURCE]
    check_elf(binary)
    return binary


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release_iso", type=Path)
    parser.add_argument("--sha256", required=True, help="recorded SHA-256 of the published ISO")
    parser.add_argument("--archive", default="/boot/root-archive.bin", help="initrd path in the ISO")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/previous-release-static")
    args = parser.parse_args()

    iso = args.release_iso.resolve()
    binary = release_lua(iso, args.sha256, args.archive)
    workdir = args.workdir.resolve()
    workdir.mkdir(parents=True, exist_ok=True)
    run = Path(tempfile.mkdtemp(prefix="run-", dir=workdir))
    overlay = run / "overlay"
    executable = overlay / LUA_TARGET.lstrip("/")
    executable.parent.mkdir(parents=True)
    executable.write_bytes(binary)
    (overlay / PROBE_PATH.lstrip("/")).write_text(PROBE, encoding="utf-8")

    command = f"exec {LUA_TARGET} {PROBE_PATH}"
    completion = f"[EXEC] {LUA_TARGET} returned code=0"
    clean = "[PROCESS-RUN] VFS handles clean"
    markers = run / "markers.json"
    markers.write_text(json.dumps({
        "run": {"cmd": [command], "command_actions": {
            command: [{"wait_marker": completion}, {"wait_marker": clean}],
        }},
        "required": [DEFAULT_READY_MARKER, "[STDOUT] [RELEASE-ABI] previous Lua file I/O PASS",
                     completion, clean],
        "forbidden": ["[PANIC]", "[USER-FAULT]"],
    }, indent=2) + "\n", encoding="utf-8")
    subprocess.run([
        sys.executable, str(ROOT / "tools/qemu_test.py"), "--build",
        "--config", "limine_sdk_terminal.conf", "--initrd-overlay", str(overlay),
        "--markers-file", str(markers), "--workdir", str(run), "--accel", "tcg",
        "--qmp-transport", "stdio", "--boot-timeout", "180", "--timeout", "260",
        "--cmd-timeout", "60", "--post-boot-delay", "3", "--settle", "3",
    ], cwd=ROOT, check=True)

    packed = read_archive((ROOT / "build/initrd.img").read_bytes())
    if packed[LUA_TARGET] != binary:
        raise ValueError("the boot archive changed the retained executable")
    receipt = {"release_iso": str(iso), "release_iso_sha256": args.sha256.lower(),
               "release_path": LUA_SOURCE, "binary_sha256": hashlib.sha256(binary).hexdigest()}
    (run / "receipt.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
    print(f"[RELEASE-ABI] exact executable and logs retained in {run}", flush=True)


if __name__ == "__main__":
    main()
