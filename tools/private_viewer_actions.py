"""Fixed keyboard fixture for the actual desktop Viewer, not a generic input hook."""
import hashlib
import json
import re
from pathlib import Path

from test_dwm_release_network import DESKTOP_READY

URL = "https://https.du.net.test/viewer"
PRESENT = "[GUI-PRESENT] app=gui_browser"
READY = "[GUI-BROWSER] surface presented OK state=private-session startup_request=0"
ORDINARY = "[GUI-BROWSER] surface presented OK state=catalog-absent startup_request=0"
CLOSED = "[GUI-BROWSER] close OK"
PAINTED = "[PRIVATE-VIEWER] verified HTTP 200 body committed"
# Screen and Viewer geometry, plus colors from the exact DWM dark SDK theme.
WIDTH, HEIGHT = 1920, 1080
CLIENT_W, CLIENT_H = 680, 440
WINDOW_BG, SURFACE = bytes.fromhex("121820"), bytes.fromhex("1c2630")
# Normalized unavailability glyph tile of the manually reviewed stock Viewer:
# identical in all eight BIOS/UEFI × E1000/no-NIC window captures. This detects
# a different foreground status, but cannot replace review of visible text.
ORDINARY_STATUS_SHA = "7cab47852e0c97df10ee1c8cc8985dd226cffd7effa9cd0dc08221642b059c8d"


def key(*codes):
    return [{"execute": "send-key", "arguments": {
        "keys": [{"type": "qcode", "data": code} for code in codes], "hold-time": 80,
    }}, {"delay_ms": 180}]


def wait(marker, occurrence=1):
    return {"wait_marker": marker, "occurrences": occurrence, "timeout": 60}


def open_viewer(index):
    if not isinstance(index, int) or not 0 <= index < 64:
        raise ValueError("private Viewer must have one bounded launcher row")
    return key("meta_l", "spc") + key("down") * index + key("ret")


def capture(path: Path):
    # Match the existing stock Viewer test: readiness is not a QEMU scanout fence.
    return [{"delay_ms": 500},
            {"execute": "screendump", "arguments": {"filename": str(path.resolve())}}]


def viewer_witness(path: Path, phase: str, previous_status=None) -> dict:
    if phase not in {"before", "response", "ordinary"}:
        raise ValueError("unknown private Viewer capture phase")
    with path.open("rb") as capture:
        size = WIDTH * HEIGHT * 3
        if (capture.readline(64).split() != [b"P6"]
                or capture.readline(64).split() != [b"1920", b"1080"]
                or capture.readline(64).split() != [b"255"]
                or path.stat().st_size - capture.tell() != size):
            raise ValueError("no complete native 1920x1080 private Viewer capture")
        pixels = capture.read(size)
    if len(pixels) != size:
        raise ValueError("private Viewer capture ended during read")

    def tile(x, y, w, h):
        return b"".join(pixels[(row * WIDTH + x) * 3:(row * WIDTH + x + w) * 3]
                        for row in range(y, y + h))

    # Locate the actual translated client by matching both window-color
    # edges, then check only interior Viewer pixels (no title/toast/cursor).
    edge = WINDOW_BG * CLIENT_W
    witnesses = []
    for y in range(HEIGHT - CLIENT_H + 1):
        row = tile(0, y, WIDTH, 1)
        pos = row.find(edge)
        while pos != -1:
            offset = pos
            x, alignment = divmod(offset, 3)
            pos = row.find(edge, offset + 3)
            if (alignment or row[max(0, offset - 3):offset] == WINDOW_BG
                    or row[offset + len(edge):offset + len(edge) + 3] == WINDOW_BG
                    or tile(x, y + CLIENT_H - 1, CLIENT_W, 1) != edge):
                continue
            if tile(x + 18, y + 300, 620, 4) != SURFACE * (620 * 4):
                continue  # no genuine on-screen body control
            url_empty = tile(x + 28, y + 28, 118, 15) == SURFACE * (118 * 15)
            body_empty = tile(x + 18, y + 132, 620, 26) == SURFACE * (620 * 26)
            status = tile(x + 10, y + 72, 420, 17)
            # Require visible accent-colored ink in the status area, not bare background.
            colors = zip(status[::3], status[1::3], status[2::3])
            if not any(r < g < b and b >= 128 for r, g, b in colors):
                continue
            status_sha = hashlib.sha256(status).hexdigest()
            if status_sha == previous_status or (status_sha == ORDINARY_STATUS_SHA) != (phase == "ordinary"):
                continue
            blank = phase != "response"
            if url_empty == blank and body_empty == blank:
                witnesses.append({"origin": [x, y], "url_empty": url_empty,
                                  "body_empty": body_empty, "status_sha256": status_sha})
    if len(witnesses) != 1:
        raise ValueError(f"{path.name}: expected one visibly painted {phase} Viewer client")
    return witnesses[0]


def phase_gate(path: Path, phase: str, previous_status=None) -> dict:
    try:
        return viewer_witness(path, phase, previous_status)
    except (OSError, ValueError) as error:
        # Do not retry the capture, arm the peer or close an unverified window.
        # Keep the original PPMs and the failure boundary for independent review.
        available = {}
        for name in ("viewer-before.ppm", "viewer-response.ppm", "viewer-ordinary.ppm"):
            saved = path.parent / name
            if saved.is_file():
                with saved.open("rb") as capture:
                    available[name] = hashlib.file_digest(capture, "sha256").hexdigest()
        (path.parent / "private-viewer-capture-failure.json").write_text(json.dumps({
            "failed_phase": phase, "error": str(error), "raw_screenshots_sha256": available,
        }, indent=2) + "\n", encoding="utf-8")
        raise


def run_scene(run, qmp, serial, *, workdir, case, index, proof, deadline):
    def steps(sequence):
        run(qmp, serial, sequence, 0, deadline)

    before, ordinary = (workdir / name for name in ("viewer-before.ppm", "viewer-ordinary.ppm"))
    reply = workdir / "viewer-response.ppm"
    steps([wait(DESKTOP_READY)] + open_viewer(index) + [wait(READY), wait(PRESENT)] + capture(before))
    initial = phase_gate(before, "before")
    if proof.dns or proof.requests or proof.replies:
        raise RuntimeError("private Viewer emitted traffic before the first capture")
    if case == "viewer-fetch":
        # Natural first Tab focuses URL, second focuses the existing Fetch button;
        # typing never submits. Only the subsequent ordinary Return activates it.
        steps(key("tab") + [{"type_text": URL, "submit": False, "key_interval_ms": 60}] + key("tab"))
        proof.arm_viewer_fetch()
        steps(key("ret") + [wait(PAINTED)] + capture(reply))
        phase_gate(reply, "response", initial["status_sha256"])

    # Lease consumed on the first launch, so the very same normal launcher
    # now opens the real stock Viewer with no private channel.
    steps(open_viewer(index) + [wait(ORDINARY), wait(PRESENT, 2)] + capture(ordinary))
    phase_gate(ordinary, "ordinary", initial["status_sha256"])
    steps(key("meta_l", "q") + [wait(CLOSED)] + key("meta_l", "q") + [wait(CLOSED, 2)])
    return (before, reply, ordinary) if case == "viewer-fetch" else (before, ordinary)


def capture_receipt(files, transcript: str) -> dict:
    authorized = re.findall(r"(?m)\[PRIVATE-VIEWER\] authorized launch pid=(\d+)\r?$", transcript)
    reaped = re.findall(r"(?m)\[PRIVATE-VIEWER\] authorized child reaped pid=(\d+) code=0\r?$", transcript)
    worker = re.findall(r"(?m)\[PRIVATE-VIEWER\] worker case=viewer-(?:fetch|close) pid=(\d+) renderer and compositor reaped\r?$", transcript)
    if len(authorized) != 1 or authorized != reaped or authorized != worker:
        raise ValueError("missing exact private Viewer launch/worker/clean reap identity")
    if (transcript.count(READY) != 1 or transcript.count(ORDINARY) != 1
            or transcript.count(CLOSED) != 2 or transcript.count("[BROWSER-RENDERER] ambient sockets denied OK") != 2
            or transcript.count(PAINTED) != int(len(files) == 3)):
        raise ValueError("missing exact normal/private Viewer presentation and renderer denials")
    phases = ("before", "response", "ordinary") if len(files) == 3 else ("before", "ordinary")
    if tuple(path.name for path in files) != tuple(f"viewer-{phase}.ppm" for phase in phases):
        raise ValueError("missing exact private Viewer capture phases")
    hashes, witnesses = {}, {}
    for path, phase in zip(files, phases):
        initial = witnesses.get("before", {}).get("status_sha256")
        witnesses[phase] = viewer_witness(path, phase, initial)
        with path.open("rb") as capture:
            hashes[path.name] = hashlib.file_digest(capture, "sha256").hexdigest()
    if len(set(hashes.values())) != len(hashes):
        raise ValueError("private Viewer scene returned duplicate captures")
    return {"viewer_pid": int(authorized[0]), "raw_screenshots_sha256": hashes,
            "visible_client_witnesses": witnesses, "exact_visible_text_review_required": True}
