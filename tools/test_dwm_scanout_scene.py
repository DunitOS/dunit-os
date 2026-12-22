#!/usr/bin/env python3
"""Qualify one native DWM scene on QEMU VirtIO 2D and Bochs fallback."""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

from check_userspace_elf import check
from dunit_cli import ROOT, TEST_ATTRIBUTES, build, create, project
from dunit_manifest import installed_manifest
from qemu_test import build_iso
import scanout_host_trace
from scanout_scene_work import evidence as work_evidence, platform as work_platform

APP = "sdk_scanout_scene_fixture"
SOURCE = ROOT / "tools/fixtures/sdk_scanout_scene"
MARK = "[SCANOUT-SCENE]"
VIDEO = {"bochs": ("std", "bochs-vbe"), "virtio": ("virtio-vga", "virtio-gpu")}
WIDTH, HEIGHT = 1920, 1080
PALETTE = tuple(bytes.fromhex(color) for color in ("244466", "286b3d", "6a3828", "523878"))
PATCH = (800, 400, 160, 100)
PATCH_RGB = bytes.fromhex("dbac32")
FRAMES = ("windowed", "fullscreen", "pointer", "overlay", "dismissed", "scrolled", "restored", "closed")
PROMOTED = "[GUI] direct_scanout promoted"
WITNESSES = (
    "ready 800x600", "fullscreen 1920x1080", "12 pointer moves without client draw",
    "scroll patch presented", "restored 800x600", "close OK",
)
CURSOR_ANCHORS = ((300, 260), (430, 300))
APP_PRESENT = f"[GUI-PRESENT] app={APP}"
APP_EXIT = f"[GUI-EXIT] app={APP} kind=0 code=0"
REAP = re.compile(r"gui_server: reaped client pid=([1-9][0-9]{0,9}) clients=([0-9]+) \(spawn slot freed\)")


def need(condition, message):
    if not condition:
        raise ValueError(message)


def wait(marker):
    return {"wait_marker": marker, "timeout": 60}


def qmp(command, **arguments):
    return {"execute": command, "arguments": arguments}


def key(code):
    return qmp("send-key", keys=[{"type": "qcode", "data": code}], **{"hold-time": 80})


def point(x, y):
    return qmp("input-send-event", events=[
        {"type": "abs", "data": {"axis": "x", "value": round(x * 32767 / (WIDTH - 1))}},
        {"type": "abs", "data": {"axis": "y", "value": round(y * 32767 / (HEIGHT - 1))}},
    ])


def actions(folder, require_promotion):
    def capture(name):
        return [{"delay_ms": 400}, qmp("screendump", filename=str(folder / f"{name}.ppm"))]

    a = [wait("gui_server: desktop ready"), wait(f"{MARK} ready 800x600"),
         point(*CURSOR_ANCHORS[0]), *capture("windowed"), key("f5"),
         wait(f"{MARK} fullscreen 1920x1080")]
    if require_promotion:
        a.append(wait(PROMOTED))
    a += capture("fullscreen")
    # Keep every injection well inside the full-surface client. No buttons,
    # wheel, drag, or app-side draw during this pointer-only phase.
    for index in range(20):
        a.extend([point(320 + index * 5, 270 + index), {"delay_ms": 60}])
    a += [point(*CURSOR_ANCHORS[1]), wait(f"{MARK} 12 pointer moves without client draw"),
          *capture("pointer"), key("f6"), *capture("overlay"), key("esc"), *capture("dismissed"),
          qmp("input-send-event", events=[
              {"type": "btn", "data": {"button": "wheel-up", "down": True}},
              {"type": "btn", "data": {"button": "wheel-up", "down": False}},
          ]), wait(f"{MARK} scroll patch presented"), *capture("scrolled"),
          key("f5"), wait(f"{MARK} restored 800x600"), *capture("restored"),
          key("f7"), wait(f"{MARK} close OK"), wait(APP_EXIT),
          wait("gui_server: reaped client pid="), *capture("closed")]
    return a


def marker_contract(folder, lane, require_promotion):
    _, backend = VIDEO[lane]
    required = [f"[DISPLAY] backend: {backend}", "[USB:xHCI] HID tablet bound",
                "gui_server: desktop ready", "setup: full desktop applied",
                "gui_server: widgets enabled=0", "gui_server: reaped client pid=",
                *(f"{MARK} {marker}" for marker in WITNESSES)]
    forbidden = ["[PANIC]", "[USER-FAULT]", "[VIRTIO-GPU] device offline", "gui_server: FAIL"]
    if lane == "virtio":
        required += ["[GUI] virtio-gpu shared_scanout enabled", "[GUI] hw_cursor enabled (cursorq)"]
    else:
        forbidden += [PROMOTED, "[GUI] hw_cursor enabled (cursorq)"]
    return {
        "description": f"One native DWM 1080p scanout scene on {backend}",
        "run": {"ready_marker": "gui_server: desktop ready",
                "actions": actions(folder, require_promotion and lane == "virtio")},
        "required": required, "forbidden": forbidden,
    }


def ppm(path, width=WIDTH, height=HEIGHT):
    data = path.read_bytes()
    header = re.match(rb"P6\s+(\d+)\s+(\d+)\s+255(?:\r\n|\n| )", data)
    need(header and tuple(map(int, header.groups())) == (width, height), f"{path.name}: wrong PPM geometry")
    pixels = data[header.end():]
    need(len(pixels) == width * height * 3, f"{path.name}: incomplete PPM")
    return pixels


def mask_pointer(pixels, width=WIDTH, height=HEIGHT, anchors=CURSOR_ANCHORS):
    # Predeclared squares around the two absolute cursor positions. Include
    # rounding margin and either backend's cursor plane. Never mask overlay or damage.
    pixels = bytearray(pixels)
    for x, y in anchors:
        left, right = max(0, x - 5), min(width, x + 64)
        top, bottom = max(0, y - 5), min(height, y + 64)
        for row in range(top, bottom):
            begin, end = (row * width + left) * 3, (row * width + right) * 3
            pixels[begin:end] = bytes(end - begin)
    return bytes(pixels)


def expected(scrolled=False):
    image = bytearray((PALETTE[0] * (WIDTH // 2) + PALETTE[1] * (WIDTH // 2)) * (HEIGHT // 2)
                      + (PALETTE[2] * (WIDTH // 2) + PALETTE[3] * (WIDTH // 2)) * (HEIGHT // 2))
    if scrolled:
        x, y, w, h = PATCH
        for row in range(y, y + h):
            begin = (row * WIDTH + x) * 3
            image[begin:begin + w * 3] = PATCH_RGB * w
    return mask_pointer(image)


def verify_frames(frames):
    baseline, scrolled = expected(), expected(scrolled=True)
    for name in ("fullscreen", "pointer", "dismissed"):
        need(frames[name] == baseline, f"{name}: fullscreen differs from exact application pixels")
    need(frames["scrolled"] == scrolled, "scroll did not update only the expected client patch")
    need(frames["overlay"] != baseline, "no visible non-cursor overlay over the fullscreen app")
    need(frames["windowed"] == frames["restored"], "restore did not recover exact windowed pixels")
    need(frames["closed"] != frames["restored"] and frames["closed"] != baseline,
         "client remained visible after close")


def verify_client_lifecycle(serial):
    """Check this scene's one client, not the low-level GPU backing lease."""
    lines = serial.splitlines()
    stdout = [line.removeprefix("[STDOUT] ") for line in lines]
    witnessed = [i for i, line in enumerate(stdout) if line.startswith(MARK + " ")]
    need([stdout[i] for i in witnessed] == [f"{MARK} {marker}" for marker in WITNESSES],
         "missing, duplicated or out-of-order scene client witnesses")
    close = witnessed[-1]
    presented = [i for i, line in enumerate(stdout) if line == APP_PRESENT]
    need(len(presented) == 1 and presented[0] < witnessed[1],
         "missing unique initial fixture publication before fullscreen")
    exits = [i for i, line in enumerate(stdout) if line.startswith(f"[GUI-EXIT] app={APP} ")]
    need(len(exits) == 1 and close < exits[0] and stdout[exits[0]] == APP_EXIT,
         "missing unique clean fixture exit after close")

    reaps = [(i, REAP.fullmatch(line)) for i, line in enumerate(stdout)
             if line.startswith("gui_server: reaped client pid=")]
    need(len(reaps) == 1 and reaps[0][1] and exits[0] < reaps[0][0],
         "missing unique client reap after fixture exit")
    _, record = reaps[0]
    pid, clients = record.groups()
    need(int(pid) < 1 << 32, "invalid reaped scene client PID")
    need(clients == "0", "fixture reap left live clients in the scene")
    # Kernel exit/wait messages are not allowed to be substituted by stdout.
    died = [i for i, line in enumerate(lines) if line == f"[PROCESS-RUN] exited pid={pid} code=0"]
    waited = [i for i, line in enumerate(lines) if line == f"[WAIT] pid={pid} kind=0 code=0"]
    need(len(died) == len(waited) == 1 and close < died[0] < waited[0] < exits[0],
         "fixture wait and reap did not match one clean process exit")
    return {"status": "passed", "exit_code": 0, "clients_remaining": 0}


def verify_run_receipt(metadata):
    result = metadata.get("result")
    need(isinstance(result, dict) and result.get("ok") is True
         and result.get("missing") == [] and result.get("forbidden") == [],
         "missing successful QEMU marker verdict")
    image = metadata.get("image")
    need(isinstance(image, dict), "missing recorded DWM scene image")
    size = image.get("bytes")
    need(image.get("profile") == "dwm" and type(size) is int and size > 0,
         "unexpected DWM scene image profile or size")
    return size


def verify_dual(logs, characterize=False, scanout_diagnostics=False):
    captures = {}
    backends = {}
    image_hashes = set()
    image_sizes = set()
    platforms = set()
    for lane in VIDEO:
        folder = logs / lane
        captures[lane] = {name: mask_pointer(ppm(folder / f"{name}.ppm")) for name in FRAMES}
        verify_frames(captures[lane])
        serial = (folder / "qemu-serial.full.log").read_text(encoding="utf-8")
        contract = marker_contract(folder, lane, not characterize)
        need(all(item in serial for item in contract["required"])
             and not any(item in serial for item in contract["forbidden"]),
             f"{lane}: stored guest evidence does not meet the marker contract")
        metadata = json.loads((folder / "qemu.json").read_text(encoding="utf-8"))
        digest = metadata["image"]["sha256"]
        need(isinstance(digest, str) and re.fullmatch(r"[a-f0-9]{64}", digest),
             f"{lane}: missing ISO provenance")
        image_hashes.add(digest)
        promoted = PROMOTED in serial
        need(not promoted or lane == "virtio", "unexpected actual promotion on Bochs")
        if lane == "virtio" and not characterize:
            need(promoted, "direct promotion not witnessed; keep P3 G2 open")
        backends[lane] = {"promoted": promoted}
        if scanout_diagnostics:
            image_sizes.add(verify_run_receipt(metadata))
            backends[lane]["client_lifecycle"] = verify_client_lifecycle(serial)
            platforms.add(work_platform(metadata, serial, lane))
            backends[lane]["scanout_work"] = work_evidence(
                serial, lane, PATCH, (WIDTH, HEIGHT), characterize,
            )
            if lane == "bochs":
                bochs_cursor = software_cursor_moved(
                    ppm(folder / "fullscreen.ppm"), ppm(folder / "pointer.ppm"),
                )
                need(characterize or bochs_cursor, "Bochs software cursor relocation not visible")
                work = backends[lane]["scanout_work"]
                work["visible_software_cursor_relocation"] = bochs_cursor
                if not bochs_cursor:
                    work["qualification"] = "open"
                    work["open"].append("Bochs software cursor relocation not visible")
    need(len(image_hashes) == 1, "the two backends did not boot the same fixture ISO")
    need(not scanout_diagnostics or len(image_sizes) == 1, "scanout fixture ISO sizes do not match")
    need(not scanout_diagnostics or len(platforms) == 1,
         "scanout work backends did not use the same firmware, accelerator and QEMU version")
    for name in FRAMES:
        need(captures["bochs"][name] == captures["virtio"][name], f"{name}: backend pixel parity failed")
    result = {
        "backends": backends,
        "image_sha256": next(iter(image_hashes)),
        "frame_sha256_excluding_cursor": {
            name: hashlib.sha256(captures["bochs"][name]).hexdigest() for name in FRAMES
        },
        "pointer_client_redraws": 0,
        "compositor_pointer_only_repaints": "not measured",
        "guest_copy_bytes": "not measured",
        "host_transfer_bytes": "not measured",
    }
    if scanout_diagnostics:
        virtio_work = backends["virtio"]["scanout_work"]
        result["same_backing_partial"] = virtio_work["same_backing_partial"]
        result["last_dma_reader"] = {
            "status": "not measured by this scene",
            "verification_suite": "tools/gpu_scanout_markers.json",
        }
        cursor = virtio_work.get("cursor_only")
        if cursor is not None:
            result["compositor_pointer_only_repaints"] = cursor["paints"]
        result["scanout_work_qualified"] = not characterize and all(
            backend["scanout_work"]["qualification"] == "passed" for backend in backends.values()
        )
    return result


def software_cursor_moved(initial, after):
    # The strict masked comparison is unchanged. Check the original Bochs
    # captures as a second oracle: cursor pixels leave the initial square and
    # appear in the final square. Both squares lie inside the first quadrant.
    def crop(pixels, anchor):
        x, y = anchor
        return b"".join(pixels[(row * WIDTH + x - 5) * 3:(row * WIDTH + x + 64) * 3]
                        for row in range(y - 5, y + 64))
    original, final = CURSOR_ANCHORS
    plain = PALETTE[0] * (69 * 69)
    sprite = crop(initial, original)
    return (sprite != plain and crop(after, original) == plain
            and crop(initial, final) == plain and crop(after, final) == sprite)


def prepare(logs, scanout_diagnostics=False):
    overlay = logs / "overlay"
    project_dir = logs / APP
    create(argparse.Namespace(path=project_dir, id=APP, name="DWM scanout scene", kind="gui"))
    (project_dir / "src/main.rs").write_text(TEST_ATTRIBUTES + SOURCE.with_suffix(".rs").read_text())
    manifest, package, app = project(project_dir)
    artifact = build(manifest, package, app)
    check(artifact.read_bytes())
    config = SOURCE.with_suffix(".toml").read_bytes()
    if scanout_diagnostics:
        config += b"\n[diagnostics]\nscanout_scene = true\n"
    destinations = {
        overlay / "app" / app.binary: artifact.read_bytes(),
        overlay / "system/share/dunit/apps" / app.id / "dunit.toml": installed_manifest(app).encode(),
        overlay / "sdk-scanout-scene.toml": config,
    }
    for path, data in destinations.items():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    return overlay


def run_trial(folder, iso, lane, accel, characterize, host_gpu_trace=False):
    folder.mkdir()
    manifest = folder / "markers.json"
    contract = marker_contract(folder, lane, not characterize)
    contract["run"]["ready_marker"] = "[TERM-007] Starting main loop"
    # This is the existing SDK GUI entry path. No alterations to stock DWM,
    # ambient rights, launcher IDs, or production display APIs.
    setup = "exec /app/setup import-desktop /sdk-scanout-scene.toml"
    launch = "exec /app/gui_server"
    contract["run"]["cmd"] = [setup, launch]
    contract["run"]["command_actions"] = {
        setup: [wait("setup: full desktop applied")],
        launch: contract["run"].pop("actions"),
    }
    manifest.write_text(json.dumps(contract, indent=2) + "\n", encoding="utf-8")
    trace = scanout_host_trace.qemu_args(folder) if host_gpu_trace else []
    subprocess.run([
        sys.executable, "tools/qemu_test.py", "--iso", str(iso), "--image-profile", "dwm",
        "--markers-file", str(manifest), "--workdir", str(folder), "--performance-record", str(folder / "qemu.json"),
        "--accel", accel, "--cpus", "4", "--mem", "768M", "--uefi", "--vga", VIDEO[lane][0],
        "--qmp-transport", "stdio", "--qemu-arg=-device", "--qemu-arg=qemu-xhci",
        "--qemu-arg=-device", "--qemu-arg=usb-tablet", "--qemu-arg=-nic", "--qemu-arg=none",
        "--boot-timeout", "180", "--cmd-timeout", "300", "--timeout", "510", *trace,
    ], cwd=ROOT, check=True, timeout=540)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--accel", choices=("kvm", "tcg"), default="tcg")
    parser.add_argument("--scanout-diagnostics", action="store_true",
                        help="check actual compositor work and distinguish rotated-full from retained-partial transfers")
    parser.add_argument("--host-gpu-trace", action="store_true",
                        help="also check QEMU GPU dispatches between the scene's screenshot captures")
    parser.add_argument("--characterize", action="store_true", help="allow missing direct promotion; do not claim qualification")
    parser.add_argument("--prepare-only", action="store_true", help="build the private SDK app and overlay; no ISO or VM")
    parser.add_argument("--iso", type=Path, help="reuse the single prepared fixture ISO")
    parser.add_argument("--verify-only", type=Path, help="check the two existing capture sets without rebuilding")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/dwm-scanout-scene")
    args = parser.parse_args()
    if args.host_gpu_trace and not args.scanout_diagnostics:
        parser.error("--host-gpu-trace requires --scanout-diagnostics")
    if args.verify_only:
        report = verify_dual(args.verify_only, args.characterize, args.scanout_diagnostics)
        if args.host_gpu_trace:
            report["qemu_host_gpu_trace"] = scanout_host_trace.evidence(args.verify_only, report, args.characterize)
        print(json.dumps(report, indent=2))
        return
    workdir = args.workdir.resolve()
    need(not workdir.is_relative_to("/dev"), "workdir must not refer to a host device directory")
    workdir.mkdir(parents=True, exist_ok=True)
    logs = Path(tempfile.mkdtemp(prefix="run-", dir=workdir))
    print(f"{MARK} logs in {logs}", flush=True)
    if args.prepare_only and args.iso:
        parser.error("--prepare-only requires building the fixture")
    if args.iso:
        iso = args.iso.resolve()
    else:
        overlay = prepare(logs, args.scanout_diagnostics)
        if args.prepare_only:
            return
        generated = build_iso("limine_sdk_terminal.conf", overlay=overlay, profile="dwm")
        iso = logs / "scene.iso"
        shutil.copyfile(generated, iso)
    for lane in VIDEO:
        run_trial(logs / lane, iso, lane, args.accel, args.characterize, args.host_gpu_trace)
    report = verify_dual(logs, args.characterize, args.scanout_diagnostics)
    if args.host_gpu_trace:
        report["qemu_host_gpu_trace"] = scanout_host_trace.evidence(logs, report, args.characterize)
    report["mode"] = "characterization" if args.characterize else "pixel/observed-promotion qualification"
    (logs / "scene.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
