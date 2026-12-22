#!/usr/bin/env python3
"""Check QEMU VirtIO-GPU dispatches inside exact screenshot capture windows."""
from __future__ import annotations

import argparse
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import re

EVENTS_FILE = "qemu-gpu-events.txt"
TRACE_FILE = "qemu-gpu.trace"
MAX_BYTES = 2 * 1024 * 1024
EVENTS = (
    "qmp_enter_screendump",
    "qmp_exit_screendump",
    "virtio_gpu_cmd_res_xfer_toh_2d",
    "virtio_gpu_cmd_res_flush",
    "virtio_gpu_cmd_set_scanout",
    "virtio_gpu_update_cursor",
    "virtio_gpu_fence_resp",
)
ENTER, EXIT, TRANSFER, FLUSH, SCANOUT, CURSOR, FENCE = EVENTS
FRAMES = ("windowed", "fullscreen", "pointer", "overlay", "dismissed", "scrolled", "restored", "closed")
PHASES = (
    ("promotion", "windowed", "fullscreen"),
    ("pointer_only", "fullscreen", "pointer"),
    ("overlay_open", "pointer", "overlay"),
    ("overlay_close", "overlay", "dismissed"),
    ("scroll", "dismissed", "scrolled"),
    ("restore", "scrolled", "restored"),
    ("client_close", "restored", "closed"),
)
RECORD = re.compile(r"(?:[0-9]+@[0-9]+\.[0-9]{6}:)?([a-z0-9_]+) (.*)")
HEX = r"0x([0-9a-f]{1,16})"
NUM = r"([0-9]{1,10})"
RE_GPU = {
    TRANSFER: re.compile(fr"res {HEX}"),
    FLUSH: re.compile(fr"res {HEX}, w {NUM}, h {NUM}, x {NUM}, y {NUM}"),
    SCANOUT: re.compile(fr"id {NUM}, res {HEX}, w {NUM}, h {NUM}, x {NUM}, y {NUM}"),
    CURSOR: re.compile(fr"scanout {NUM}, x {NUM}, y {NUM}, [a-zA-Z0-9_-]+, res {HEX}"),
    FENCE: re.compile(fr"fence {HEX}"),
}


@dataclass(frozen=True)
class Event:
    record: int
    name: str
    resource: int | None = None
    rectangle: tuple[int, int, int, int] | None = None
    pointer: tuple[int, int, int] | None = None


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def qemu_args(folder):
    """Use QEMU's text log trace backend; normal fixtures opt out."""
    input_path = (folder / EVENTS_FILE).resolve()
    output_path = (folder / TRACE_FILE).resolve()
    require("," not in str(input_path) and "," not in str(output_path),
            "QEMU trace paths must not contain commas")
    input_path.write_text("\n".join(EVENTS) + "\n", encoding="ascii")
    return ["--qemu-arg=-trace", f"--qemu-arg=events={input_path},file={output_path}"]


def marker_capture_directory(folder, lane, frames=FRAMES):
    """Bind replay to the original harness action paths, even after moving logs."""
    manifest = folder / "markers.json"
    if not manifest.is_file():
        return None  # Older direct QMP traces did not retain the action manifest.
    raw = json.loads(manifest.read_text(encoding="utf-8"))
    run = raw.get("run") if isinstance(raw, dict) else None
    groups = run.get("command_actions") if isinstance(run, dict) else None
    require(frames and isinstance(groups, dict) and all(
        isinstance(actions, list) and all(isinstance(a, dict) for a in actions)
        for actions in groups.values()), f"{lane}: malformed screenshot action manifest")
    args = [a.get("arguments") for actions in groups.values()
            for a in actions if a.get("execute") == "screendump"]
    targets = [a.get("filename") if isinstance(a, dict) else None for a in args]
    require(len(targets) == len(frames) and all(isinstance(path, str) for path in targets),
            f"{lane}: wrong screenshot action count or path")
    paths = [Path(path) for path in targets]
    parent = paths[0].parent
    require(parent.name == lane and parent.is_absolute() and ".." not in parent.parts
            and all(path.parent == parent for path in paths)
            and tuple(path.name for path in paths) == tuple(name + ".ppm" for name in frames),
            f"{lane}: wrong screenshot action directory or order")
    return parent


def read_trace(data, lane, frames=FRAMES, *, capture_directory=None):
    frames = tuple(frames)
    require(frames and len(frames) == len(set(frames)), "invalid screenshot capture contract")
    pending = None
    captures = {}
    atomic_tokens = set()
    events = []
    for record, line in enumerate(data.splitlines()):
        match = RECORD.fullmatch(line)
        require(match and len(line) <= 4096, f"{lane}: malformed QEMU trace at line {record + 1}")
        name, payload = match.groups()
        if name == ENTER:
            require(pending is None and len(captures) < len(frames),
                    f"{lane}: unexpected parallel or extra screenshot capture")
            args = json.loads(payload)
            require(isinstance(args, dict) and isinstance(args.get("filename"), str),
                    f"{lane}: QMP screenshot has no filename")
            path = Path(args["filename"])
            goal = frames[len(captures)]
            filename = goal + ".ppm"
            atomic = re.fullmatch(r"\.capture-([a-z0-9_]{8})-" + re.escape(filename), path.name)
            require(path.parent.name == lane and (capture_directory is None or path.parent == capture_directory)
                    and (path.name == filename or atomic),
                    f"{lane}: unexpected screenshot filename or capture order")
            if atomic:
                # QmpClient.screendump captures to a same-directory mkstemp file,
                # then validates the PPM and atomically renames it to the action path.
                require(capture_directory is not None and atomic[1] not in atomic_tokens,
                        f"{lane}: unbound or reused atomic capture token")
                atomic_tokens.add(atomic[1])
            pending = (goal, record)
        elif name == EXIT:
            require(pending is not None, f"{lane}: screenshot exit without entry")
            require(payload.rsplit(" ", 1)[-1] == "1", f"{lane}: QEMU screenshot failed")
            goal, start = pending
            captures[goal] = (start, record)
            pending = None
        else:
            pattern = RE_GPU.get(name)
            match = pattern.fullmatch(payload) if pattern else None
            require(match, f"{lane}: unexpected or malformed GPU trace event {name}")
            fields = match.groups()
            if name == TRANSFER:
                event = Event(record, name, int(fields[0], 16))
            elif name == FLUSH:
                resource, w, h, x, y = fields
                require(int(w) and int(h), f"{lane}: empty QEMU flush rectangle")
                event = Event(record, name, int(resource, 16), tuple(map(int, (x, y, w, h))))
            elif name == CURSOR:
                event = Event(record, name, int(fields[-1], 16), pointer=tuple(map(int, fields[:3])))
            else:
                event = Event(record, name)
            events.append(event)

    require(pending is None and tuple(captures) == frames, f"{lane}: incomplete QEMU screenshot trace")
    if lane == "bochs":
        require(not events, "Bochs trace contains VirtIO-GPU dispatches")
    return captures, events


def describe(events):
    names = (("transfer_to_host_2d", TRANSFER), ("resource_flush", FLUSH),
             ("set_scanout", SCANOUT), ("cursor", CURSOR), ("fence_response", FENCE))
    result = {key: sum(event.name == name for event in events) for key, name in names}
    result["flushes"] = [
        {"resource": f"0x{event.resource:x}", "rectangle": event.rectangle}
        for event in events if event.name == FLUSH
    ]
    return result


def scroll_matches(events, rectangle):
    """Match dispatched transfer then flush by resource, never infer transfer byte count."""
    forwarded = set()
    matched = []
    for event in events:
        if event.name == TRANSFER:
            forwarded.add(event.resource)
        elif event.name == FLUSH and event.resource in forwarded:
            forwarded.remove(event.resource)
            if event.rectangle == rectangle:
                matched.append(f"0x{event.resource:x}")
    return matched


def evidence(folder, scene, characterize=False):
    """Report observed host event order, not transfer duration or device completion."""
    image = scene.get("image_sha256")
    require(isinstance(image, str) and re.fullmatch(r"[a-f0-9]{64}", image),
            "missing verified scanout scene image provenance")
    guest = scene.get("backends", {}).get("virtio", {}).get("scanout_work", {})
    rectangle = guest.get("scroll_rectangle")
    valid_rectangle = (isinstance(rectangle, (list, tuple)) and len(rectangle) == 4
                       and all(type(value) is int and value >= 0 for value in rectangle)
                       and 0 < rectangle[2] <= 1920 - rectangle[0]
                       and 0 < rectangle[3] <= 1080 - rectangle[1])
    require(characterize or valid_rectangle, "missing verified accepted guest scroll rectangle")
    reasons = []
    lanes = {}
    for lane in ("bochs", "virtio"):
        root = folder / lane
        metadata = json.loads((root / "qemu.json").read_text(encoding="utf-8"))
        require(metadata.get("image", {}).get("sha256") == image,
                f"{lane}: QEMU trace and scene have different image provenance")
        require((root / EVENTS_FILE).read_text(encoding="ascii").splitlines() == list(EVENTS),
                f"{lane}: missing or changed QEMU event selection")
        with (root / TRACE_FILE).open("rb") as stream:
            raw = stream.read(MAX_BYTES + 1)
        require(0 < len(raw) <= MAX_BYTES, f"{lane}: missing or oversized QEMU GPU trace")
        captures, events = read_trace(raw.decode("utf-8"), lane,
                                     capture_directory=marker_capture_directory(root, lane))
        lanes[lane] = {
            "sha256": hashlib.sha256(raw).hexdigest(),
            "captures": len(captures),
            "total": describe(events),
            "phases": {},
        }
        for phase, first, last in PHASES:
            begin, end = captures[first][1], captures[last][0]
            interval = [event for event in events if begin < event.record < end]
            phase_report = describe(interval)
            lanes[lane]["phases"][phase] = phase_report
            if lane != "virtio":
                continue
            if phase == "pointer_only":
                positions = {event.pointer for event in interval if event.pointer is not None}
                phase_report["distinct_cursor_positions"] = len(positions)
                if len(positions) < 2 or any(event.name in (TRANSFER, FLUSH, SCANOUT) for event in interval):
                    reasons.append("QEMU pointer window lacked distinct cursor-only activity")
            if phase == "scroll":
                matches = scroll_matches(interval, tuple(rectangle)) if valid_rectangle else []
                phase_report["transferred_then_flushed_resources"] = matches
                if len(matches) != 1:
                    reasons.append("QEMU scroll window lacked one unambiguous resource transfer and matching flush")

    require(characterize or not reasons, "; ".join(reasons))
    return {
        "qualification": "open" if reasons else "passed",
        "open": reasons,
        "image_sha256": image,
        "lanes": lanes,
        "scope": "QEMU command dispatch records bracketed by successful screenshot captures",
        "unmeasured": ["transfer rectangle and bytes", "command success from trace alone",
                       "phase wall time", "host DMA or physical scanout"],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="directory containing both archived QEMU lanes")
    parser.add_argument("--characterize", action="store_true", help="retain explicitly open trace gates")
    args = parser.parse_args()
    scene = json.loads((args.folder / "scene.json").read_text(encoding="utf-8"))
    print(json.dumps(evidence(args.folder, scene, args.characterize), indent=2))


if __name__ == "__main__":
    main()
