#!/usr/bin/env python3
"""Private actual native GUI Resource Graph scenario, not a release image."""
import argparse
import json
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
TOOLS = HERE.parents[1]
ROOT = TOOLS.parent
sys.path.insert(0, str(TOOLS))
from check_image_profile import read_archive
from pack_initrd import pack


def shortcut(key):
    def event(code, down):
        return {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": code}}}
    return [
        {"execute": "input-send-event", "arguments": {"events": [event("meta_l", True), event(key, True)]}},
        {"delay_ms": 100},
        {"execute": "input-send-event", "arguments": {"events": [event(key, False), event("meta_l", False)]}},
    ]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--fixture", type=Path, required=True)
    p.add_argument("--gui-server", type=Path, required=True)
    p.add_argument("--peer", type=Path, required=True)
    p.add_argument("--baseline-archive", type=Path, required=True)
    p.add_argument("--out-dir", type=Path, required=True)
    args = p.parse_args()
    subprocess.run([sys.executable, str(TOOLS / "check_userspace_elf.py"), "--arch", "x86_64",
                    str(args.fixture), str(args.gui_server), str(args.peer)], check=True)
    entries = read_archive(args.baseline_archive.read_bytes())
    additions = {
        "/app/native_resource_graph_window": args.fixture.read_bytes(),
        "/app/gui_server": args.gui_server.read_bytes(),
        "/app/gui_shbuf_peer": args.peer.read_bytes(),
        "/system/share/dwm/default.toml": (HERE / "desktop.toml").read_bytes(),
        "/assets/dwm/default.toml": (HERE / "desktop.toml").read_bytes(),
        "/system/share/dunit/apps/native_resource_graph_window/dunit.toml": (HERE / "dunit.toml").read_bytes(),
    }
    dwm_assets = [path for path in (ROOT / "assets/dwm").rglob("*")
                  if path.is_file() and path != ROOT / "assets/dwm/default.toml"]
    for path in [*dwm_assets,
                 ROOT / "assets/fonts/DejaVuSans.ttf", ROOT / "assets/fonts/DejaVuSansMono.ttf",
                 ROOT / "assets/wallpapers/wallpaper.bmp", ROOT / "assets/images/logo.rgba",
                 ROOT / "assets/icons/calculator.rgba"]:
        additions["/" + path.relative_to(ROOT).as_posix()] = path.read_bytes()
    if entries.keys() & additions.keys():
        raise ValueError("baseline contains private fixture or desktop entries; use the Minimal archive")
    entries.update(additions)
    args.out_dir.mkdir(parents=True, exist_ok=True)
    (args.out_dir / "root-archive.bin").write_bytes(pack(list(entries.items())))
    cmd = "exec /app/gui_server"
    actions = [
        {"wait_marker": "gui_server: desktop ready", "timeout": 90},
        {"wait_marker": "[GRAPHWIN] opened and real first frame ready", "timeout": 60},
        {"delay_ms": 800},
        {"execute": "screendump", "arguments": {"filename": str((args.out_dir / "ready.ppm").resolve())}},
        {"execute": "send-key", "arguments": {"keys": [{"type": "qcode", "data": "a"}], "hold-time": 80}},
        {"wait_marker": "[GRAPHWIN] painting stale-configure probe", "timeout": 30},
        *shortcut("m"),
        {"wait_marker": "[GRAPHWIN] actual DestroySurface ack retired old observation; replacement configured and repainted", "timeout": 60},
        {"delay_ms": 800},
        {"execute": "screendump", "arguments": {"filename": str((args.out_dir / "recovered.ppm").resolve())}},
        *shortcut("m"),
        {"wait_marker": "[GRAPHWIN] actual restored geometry and frame ready", "timeout": 60},
        *shortcut("q"),
        {"wait_marker": "[GRAPHWIN] explicit Disconnect ack; session and current surface consumed; no fictitious destroy", "timeout": 30},
        {"wait_marker": "[GUI-EXIT] app=native_resource_graph_window kind=0 code=0", "timeout": 30},
        {"wait_marker": "clients=0 (spawn slot freed)", "timeout": 30},
    ]
    manifest = {
        "run": {"ready_marker": "[TERM-007] Starting main loop", "cmd": [cmd], "command_actions": {cmd: actions}},
        "required": [
            "gui_server: cross-process shared buffer OK", "gui_server: desktop ready",
            "[GRAPHWIN] opened and real first frame ready", "[GRAPHWIN] painting stale-configure probe",
            "[GRAPHWIN] actual DestroySurface ack retired old observation; replacement configured and repainted",
            "[GRAPHWIN] actual restored geometry and frame ready",
            "[GRAPHWIN] explicit Disconnect ack; session and current surface consumed; no fictitious destroy",
            "[GUI-EXIT] app=native_resource_graph_window kind=0 code=0", "clients=0 (spawn slot freed)",
        ],
        "forbidden": ["[PANIC]", "[SDK] PANIC", "application failed:", "gui_server: FAIL", "gui_server: PANIC"],
    }
    (args.out_dir / "markers.json").write_text(json.dumps(manifest, indent=2) + "\n")


if __name__ == "__main__":
    main()
