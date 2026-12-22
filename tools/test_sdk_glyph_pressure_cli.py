#!/usr/bin/env python3
"""Build a foreground Dunit CLI to verify exact glyph masks under cache pressure."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

from check_userspace_elf import check
from dunit_cli import ROOT, TEST_ATTRIBUTES, build, create, project

APP = "sdk_glyph_pressure_fixture"
EXECUTABLE = f"/app/{APP}"
LOAD = f"[EXEC] loading {EXECUTABLE}"
EXIT = f"[EXEC] {EXECUTABLE} returned code=0"
WITNESS = "[GLYPH-PRESSURE] exact 640 masks; LRU and budgets OK"
FORBIDDEN = ("[PANIC]", "[USER-FAULT]", "[SDK] PANIC")


def contract():
    command = f"exec {EXECUTABLE}"
    return {
        "description": "Foreground SDK glyph cache pressure, exact raster masks and LRU",
        "run": {
            "config": "limine_sdk_terminal.conf",
            "image_profile": "dwm",
            "cmd": [command],
            "command_actions": {command: [
                {"wait_marker": WITNESS, "timeout": 60},
                {"wait_marker": EXIT, "timeout": 60},
            ]},
        },
        "required": ["[TERM-007] Starting main loop", WITNESS, EXIT],
        "forbidden": list(FORBIDDEN),
    }


def verify_foreground(serial):
    """Match the exact foreground command only, not a later unrelated desktop run."""
    lines = serial.splitlines()
    starts = [i for i, line in enumerate(lines) if line == LOAD]
    ended = [i for i, line in enumerate(lines) if line.startswith(f"[EXEC] {EXECUTABLE} ")]
    witnesses = [i for i, line in enumerate(lines) if line == "[STDOUT] " + WITNESS]
    if (len(starts) != 1 or len(witnesses) != 1 or len(ended) != 1
            or not starts[0] < witnesses[0] < ended[0] or lines[ended[0]] != EXIT):
        raise ValueError("missing unique exact glyph witness and its clean foreground exit")
    if any(line.startswith("[EXEC] loading ") for line in lines[starts[0] + 1:ended[0]]):
        raise ValueError("another foreground command interrupted glyph pressure")
    if any(marker in line for line in lines[starts[0]:ended[0] + 1] for marker in FORBIDDEN):
        raise ValueError("glyph pressure foreground command reported a guest failure")
    return {"masks": 640, "lru_and_budgets": True, "foreground_exit_code": 0}


def stage_foreground_executable(elf, overlay):
    """Only immutable program bytes are installed, not a desktop catalog entry."""
    info = check(elf)
    target = overlay / EXECUTABLE.lstrip("/")
    target.parent.mkdir(parents=True, exist_ok=False)
    target.write_bytes(elf)
    return {"path": EXECUTABLE, "sha256": hashlib.sha256(elf).hexdigest(), **info}


def prepare(output):
    folder = output / "project"
    create(argparse.Namespace(path=folder, id=APP, name="Glyph cache pressure", kind="cli"))
    (folder / "src/main.rs").write_text(
        TEST_ATTRIBUTES + (ROOT / "tools/fixtures/sdk_glyph_pressure.rs").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    with (folder / "Cargo.toml").open("a", encoding="utf-8") as manifest:
        manifest.write("\ndunit_text = { path = " + json.dumps(str(ROOT / "runtime/dunit-text")) + " }\n")
    manifest, package, app = project(folder)
    artifact = build(manifest, package, app)
    overlay = output / "overlay"
    info = stage_foreground_executable(artifact.read_bytes(), overlay)
    (output / "fixture-elf.json").write_text(json.dumps(info, indent=2) + "\n", encoding="utf-8")
    markers = output / "markers.json"
    markers.write_text(json.dumps(contract(), indent=2) + "\n", encoding="utf-8")
    return overlay, markers


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--output", type=Path, help="new directory for the standalone foreground test")
    mode.add_argument("--verify-only", type=Path, metavar="SERIAL", help="check the foreground command in a saved serial log")
    parser.add_argument("--prepare-only", action="store_true", help="build the ELF and overlay without QEMU")
    args = parser.parse_args()
    if args.verify_only:
        if args.prepare_only:
            parser.error("--prepare-only requires --output")
        print(json.dumps(verify_foreground(args.verify_only.read_text(encoding="utf-8")), indent=2))
        return
    output = args.output.resolve()
    output.mkdir(parents=True)
    os.environ.setdefault("RUSTUP_TOOLCHAIN", "nightly")
    overlay, markers = prepare(output)
    if args.prepare_only:
        return
    run = output / "run"
    subprocess.run([
        sys.executable, str(ROOT / "tools/qemu_test.py"), "--build",
        "--config", "limine_sdk_terminal.conf", "--image-profile", "dwm",
        "--initrd-overlay", str(overlay), "--markers-file", str(markers),
        "--accel", "tcg", "--cpus", "1", "--qmp-transport", "stdio",
        "--workdir", str(run), "--performance-record", str(run / "metadata.json"),
        "--timeout", "360", "--cmd-timeout", "120",
    ], cwd=ROOT, check=True)
    report = verify_foreground((run / "qemu-serial.full.log").read_text(encoding="utf-8"))
    (run / "glyph-pressure.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
