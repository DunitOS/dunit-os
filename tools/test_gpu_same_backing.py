#!/usr/bin/env python3
"""Verify same-active-backing partial scanout on the QEMU VirtIO 2D test lane."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from check_image_profile import verify_entries
from check_userspace_elf import check
from dunit_cli import ROOT
from release_archive import DEFAULT_ARCHIVE, load_release_archive
from scanout_host_trace import (
    EVENTS, EVENTS_FILE, FLUSH, MAX_BYTES, SCANOUT, TRACE_FILE, TRANSFER,
    marker_capture_directory, qemu_args, read_trace, scroll_matches,
)
from test_dwm_scanout_scene import APP as DWM_FIXTURE, HEIGHT, WIDTH, key, need, ppm, qmp, wait

APP = "/app/gpu_scanout_test"
COMMAND = f"exec {APP} same-backing"
READY = "[TERM-007] Starting main loop"
BACKEND = "[DISPLAY] backend: virtio-gpu"
RETIRE = "[GPU-SCANOUT] last DMA reader retained and released backing OK"
OK = "[GPU-SAME-BACKING] OK"
EXIT = f"[EXEC] {APP} returned code=0"
CLEAN = "[PROCESS-RUN] VFS handles clean"
STAGES = (
    ("a-full", "[GPU-SAME-BACKING] A full fenced", "f5"),
    ("b-full", "[GPU-SAME-BACKING] B full fenced", "f6"),
    ("a-control", "[GPU-SAME-BACKING] A control fenced", "f7"),
    ("a-patch", "[GPU-SAME-BACKING] A patch fenced", "f8"),
)
FRAMES = tuple(name for name, _, _ in STAGES)
FULL = (0, 0, WIDTH, HEIGHT)
CONTROL = (16, 16, 32, 24)
PATCH = (800, 400, 160, 100)
A = bytes.fromhex("244466")
B = bytes.fromhex("286b3d")
PATCH_COLOR = bytes.fromhex("dbac32")
PRIVATE_CONFIG = "limine_sdk_terminal.conf"
PRIVATE_CONTRACT = "private-image-contract.json"
FORBIDDEN = ("[PANIC]", "[USER-FAULT]", "[VIRTIO-GPU] device offline", "[DISPLAY] backend: bochs-vbe",
             "[GPU-SCANOUT] FAIL", "[PROCESS-RUN] VFS handles leaked")


def manifest(folder, private_dwm=False):
    actions = []
    for name, marker, ack in STAGES:
        actions += [wait(marker), qmp("screendump", filename=str(folder / f"{name}.ppm")), key(ack)]
    actions.append(wait(EXIT))
    return {
        "run": {"config": PRIVATE_CONFIG if private_dwm else "limine_test_terminal.conf",
                "vga": "virtio-vga", "cmd": [COMMAND],
                "command_actions": {COMMAND: actions}},
        "required": [READY, BACKEND, *(marker for _, marker, _ in STAGES), RETIRE, OK, EXIT, CLEAN],
        "forbidden": list(FORBIDDEN),
    }


def verify_guest(serial):
    need(not any(marker in serial for marker in FORBIDDEN), "failure in same-backing guest")
    lines = [line.removeprefix("[STDOUT] ") for line in serial.splitlines()]
    ready = [i for i, line in enumerate(lines) if READY in line]
    need(len(ready) == 1 and lines.count(BACKEND) == 1, "invalid guest boot/backend evidence")
    ordered = [*(marker for _, marker, _ in STAGES), RETIRE, OK, EXIT]
    need(all(lines.count(marker) == 1 for marker in ordered), "missing or duplicate same-backing stage")
    where = [lines.index(marker) for marker in ordered]
    need(where == sorted(where) and ready[0] < where[0] and CLEAN in lines[where[-1] + 1:],
         "same-backing stages out of order or no clean cleanup after exit")


def verify_pixels(frames, width=WIDTH, height=HEIGHT, rect=PATCH):
    x, y, w, h = rect
    need(0 <= x < x + w <= width and 0 <= y < y + h <= height, "invalid oracle patch bounds")
    base = A * (width * height)
    changed = bytearray(base)
    for row in range(y, y + h):
        start = (row * width + x) * 3
        changed[start:start + w * 3] = PATCH_COLOR * w
    for name, wanted in (("a-full", base), ("b-full", B * (width * height)),
                         ("a-control", base), ("a-patch", changed)):
        need(frames.get(name) == wanted, f"{name}: exact framebuffer comparison failed")


def verify_trace(raw, lane, *, capture_directory=None):
    captures, events = read_trace(raw, lane, frames=FRAMES, capture_directory=capture_directory)

    def commands(first, last, rectangle, switch):
        begin, end = captures[first][1], captures[last][0]
        observed = [e for e in events if begin < e.record < end and e.name in (SCANOUT, TRANSFER, FLUSH)]
        expected = [SCANOUT, TRANSFER, FLUSH] if switch else [TRANSFER, FLUSH]
        need([item.name for item in observed] == expected, f"{last}: unexpected QEMU 2D command order")
        matches = scroll_matches(observed, rectangle)
        need(len(matches) == 1, f"{last}: missing transfer and matching flush rectangle")
        return matches[0]

    b = commands("a-full", "b-full", FULL, True)
    a = commands("b-full", "a-control", CONTROL, True)
    patched = commands("a-control", "a-patch", PATCH, False)
    need(a != b and a == patched, "patch did not use the same active QEMU resource")
    return {"control_and_patch_resource": a, "alternate_resource": b, "patch_flush_rectangle": PATCH,
            "patch_set_scanout_commands": 0}


def verify_private_payload(entries, fixture_sha256):
    """Audit the stock DWM payload plus exactly the two known fixture apps."""
    profile_entries = dict(entries)
    for path in (APP, f"/app/{DWM_FIXTURE}"):
        extra = profile_entries.pop(path, None)
        need(extra is not None, f"missing private DWM fixture app: {path}")
        check(extra)
        if path == APP:
            need(hashlib.sha256(extra).hexdigest() == fixture_sha256,
                 "private DWM ISO has the wrong same-backing fixture ELF")
    verify_entries(profile_entries, "dwm")
    return hashlib.sha256(entries[f"/app/{DWM_FIXTURE}"]).hexdigest()


def inspect_private_dwm(iso, expected):
    image_sha256, fixture_sha256 = expected
    entries, initrd_sha256 = load_release_archive(iso, image_sha256, DEFAULT_ARCHIVE)
    desktop_sha256 = verify_private_payload(entries, fixture_sha256)
    del entries
    with tempfile.TemporaryDirectory(prefix="gpu-test-boot-") as temporary:
        config = Path(temporary) / "limine.conf"
        subprocess.run([
            "xorriso", "-osirrox", "on", "-indev", str(iso),
            "-extract", "/boot/limine/limine.conf", str(config),
        ], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        boot = config.read_bytes()
    need(boot == (ROOT / PRIVATE_CONFIG).read_bytes(), "wrong private DWM SDK terminal boot config")
    return {
        "profile": "dwm", "iso_sha256": image_sha256, "fixture_sha256": fixture_sha256,
        "desktop_fixture_sha256": desktop_sha256, "initrd_sha256": initrd_sha256, "boot_config_sha256": hashlib.sha256(boot).hexdigest(),
    }


def check_private_run(folder, expected, digest, guest, serial):
    contract = json.loads((folder / PRIVATE_CONTRACT).read_text(encoding="utf-8"))
    image_sha256, fixture_sha256 = expected
    need(isinstance(contract, dict) and contract.get("profile") == "dwm"
         and contract.get("iso_sha256") == digest == image_sha256
         and contract.get("fixture_sha256") == fixture_sha256
         and all(isinstance(contract.get(key), str) and re.fullmatch(r"[a-f0-9]{64}", contract[key])
                 for key in ("initrd_sha256", "desktop_fixture_sha256"))
         and contract.get("boot_config_sha256") == hashlib.sha256((ROOT / PRIVATE_CONFIG).read_bytes()).hexdigest(),
         "private DWM capture is not bound to the inspected ISO and fixture")
    command = guest.get("qemu_command")
    need(isinstance(command, list), "missing private DWM QEMU command")
    devices = [v for k, v in zip(command, command[1:]) if k == "-device"]
    vgas = [v for k, v in zip(command, command[1:]) if k == "-vga"]
    need(devices == ["virtio-vga,xres=1920,yres=1080"] and vgas == ["none"]
         and all(type(guest.get(key)) is int and guest[key] == 4 for key in (
             "emulator_vcpus", "kernel_online_cpus", "dispatch_cpus"))
         and "[BOOT] firmware=UEFI" in serial.splitlines(),
         "wrong private DWM UEFI VirtIO-GPU device or CPU topology")
    return contract


def verify(folder, private_dwm=None):
    metadata = json.loads((folder / "qemu.json").read_text(encoding="utf-8"))
    image, guest, result = (metadata.get(key, {}) for key in ("image", "guest", "result"))
    digest = image.get("sha256")
    need(isinstance(digest, str) and re.fullmatch(r"[a-f0-9]{64}", digest)
         and image.get("profile") == ("dwm" if private_dwm else "full")
         and guest.get("machine") == "q35,accel=tcg"
         and result.get("ok") is True and result.get("missing") == result.get("forbidden") == [],
         "wrong QEMU profile, accelerator, image or marker verdict")
    serial = (folder / "qemu-serial.full.log").read_text(encoding="utf-8")
    verify_guest(serial)
    contract = check_private_run(folder, private_dwm, digest, guest, serial) if private_dwm else None
    frames = {name: ppm(folder / f"{name}.ppm") for name in FRAMES}
    verify_pixels(frames)
    need((folder / EVENTS_FILE).read_text(encoding="ascii").splitlines() == list(EVENTS),
         "missing exact QEMU event selection")
    with (folder / TRACE_FILE).open("rb") as trace:
        data = trace.read(MAX_BYTES + 1)
    need(0 < len(data) <= MAX_BYTES, "missing or oversized QEMU trace")
    trace = verify_trace(data.decode("ascii"), folder.name,
                         capture_directory=marker_capture_directory(folder, folder.name, FRAMES))
    return {
        "scope": "low-level VirtIO-GPU fixture in QEMU TCG, not the DWM scene",
        "image_sha256": digest, "trace_sha256": hashlib.sha256(data).hexdigest(),
        "frame_sha256": {name: hashlib.sha256(frame).hexdigest() for name, frame in frames.items()},
        "trace": trace, "last_dma_reader_fixture": "passed",
        **({"private_image_contract": contract} if contract else {}),
        "unmeasured": ["physical display", "host transfer bytes", "DWM retained backing branch"],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--iso", type=Path, help="reuse an exact full smoke ISO with the fixture")
    source.add_argument("--verify-only", type=Path, help="verify saved traces/PPMs; no QEMU")
    parser.add_argument("--private-dwm", nargs=2, metavar=("ISO_SHA256", "FIXTURE_SHA256"),
                        help="opt into a supplied private SDK terminal DWM ISO with both fixtures")
    parser.add_argument("--output", type=Path, default=ROOT / "build/gpu-same-backing")
    args = parser.parse_args()
    if args.private_dwm and (not (args.iso or args.verify_only)
                             or not all(re.fullmatch(r"[a-f0-9]{64}", digest) for digest in args.private_dwm)):
        parser.error("--private-dwm needs --iso or --verify-only and two exact lowercase SHA-256 digests")
    if args.verify_only:
        print(json.dumps(verify(args.verify_only, args.private_dwm), indent=2))
        return
    folder = (args.output / "virtio").resolve()
    need(not folder.is_relative_to("/dev"), "GPU fixture output must not be a device directory")
    contract = inspect_private_dwm(args.iso.resolve(), args.private_dwm) if args.private_dwm else None
    folder.mkdir(parents=True)
    if contract:
        (folder / PRIVATE_CONTRACT).write_text(json.dumps(contract, indent=2) + "\n", encoding="utf-8")
    markers = folder / "markers.json"
    markers.write_text(json.dumps(manifest(folder, bool(contract)), indent=2) + "\n", encoding="utf-8")
    subprocess.run([
        sys.executable, str(ROOT / "tools/qemu_test.py"),
        *(["--iso", str(args.iso.resolve())] if args.iso else ["--build"]),
        "--image-profile", "dwm" if contract else "full",
        *(["--uefi"] if contract else []),
        "--markers-file", str(markers), "--workdir", str(folder),
        "--performance-record", str(folder / "qemu.json"), "--accel", "tcg", "--cpus", "4",
        "--qmp-transport", "stdio", "--boot-timeout", "180", "--cmd-timeout", "120", "--timeout", "330",
        *qemu_args(folder),
    ], cwd=ROOT, timeout=360, check=True)
    result = verify(folder, args.private_dwm)
    (folder / "result.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
