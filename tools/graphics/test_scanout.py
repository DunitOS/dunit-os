#!/usr/bin/env python3
"""Compare five native OSMesa frames on a Minimal ISO against exact RGB images."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools"))
from test_dwm_scanout_scene import VIDEO, key, need, ppm, qmp, wait

WIDTH, HEIGHT = 1024, 768
APP = "/app/graphics_scanout"
CMD = "exec " + APP
EXIT = f"[EXEC] {APP} returned code=0"
COLORS = ("203f5b", "106958", "7e364a", "604b9c", "203f5b")


def expected(index):
    image = bytearray.fromhex(COLORS[index]) * (WIDTH * HEIGHT)

    def rect(x, y, w, h, color):
        row = bytes.fromhex(color) * w
        for line in range(y, y + h):
            start = (line * WIDTH + x) * 3
            image[start:start + len(row)] = row

    x = (97, 180, 263, 346, 97)[index]
    rect(x, 109, 217, 131, "f1a129")
    rect(x + 95, 188, 169, 126, "3cd3e2")
    if index == 4:
        rect(17, 29, 61, 43, "ffffff")
    return image


def verify(folder):
    for i in range(len(COLORS)):
        image = ppm(folder / f"{i}.ppm", WIDTH, HEIGHT)
        reference = expected(i)
        if image != reference:
            offset = next(n for n, (a, b) in enumerate(zip(image, reference)) if a != b)
            y, x = divmod(offset // 3, WIDTH)
            start = offset - offset % 3
            raise ValueError(f"{folder.name} frame {i} pixel ({x},{y}) "
                             f"got {image[start:start+3].hex()} expected {reference[start:start+3].hex()}")
    print(f"{folder.name}: {len(COLORS)} complete {WIDTH}x{HEIGHT} frames match", flush=True)


def manifest(folder, backend):
    vga, driver = VIDEO[backend]
    mode = "fenced" if backend == "virtio" else "copy"
    stages = [f"[GL-SCANOUT] frame={i} {mode}" for i in range(len(COLORS))]
    actions = []
    for i, marker in enumerate(stages):
        actions.extend([wait(marker), qmp("screendump", filename=str(folder / f"{i}.ppm")),
                        key(f"f{i+5}")])
    actions.append(wait(EXIT))
    return {
        "run": {"config": "limine_minimal.conf", "vga": vga, "trusted_entropy": True,
                "cmd": [CMD], "command_actions": {CMD: actions}},
        "required": ["[TERM-007] Starting main loop", f"[DISPLAY] backend: {driver}",
                     *stages, "[GL-SCANOUT] released", EXIT, "[PROCESS-RUN] VFS handles clean"],
        "forbidden": ["[PANIC]", "[USER-FAULT]", "[VIRTIO-GPU] device offline",
                      "[GL-SCANOUT] FAIL", "[PROCESS-RUN] VFS handles leaked"],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--iso", type=Path, default=ROOT / "build/microkernel.iso")
    parser.add_argument("--backend", choices=VIDEO)
    parser.add_argument("--qemu-arg", action="append", default=[])
    args = parser.parse_args()
    base = Path(tempfile.mkdtemp(dir=ROOT / "build", prefix="graphics-capture-"))
    print(f"Capture evidence: {base}", flush=True)
    for backend in ([args.backend] if args.backend else ["virtio", "bochs"]):
        folder = base / backend
        folder.mkdir()
        markers = folder / "markers.json"
        markers.write_text(json.dumps(manifest(folder, backend), indent=2) + "\n")
        subprocess.run([sys.executable, "tools/qemu_test.py", "--image-profile", "minimal",
                        "--iso", str(args.iso.resolve()), "--markers-file", str(markers),
                        "--workdir", str(folder), "--qmp-transport", "stdio", "--accel", "tcg",
                        "--cpus", "2", "--mem", "1024M", "--boot-timeout", "120",
                        "--timeout", "240", "--cmd-timeout", "120", "--settle", "3",
                        *[f"--qemu-arg={a}" for a in args.qemu_arg]], cwd=ROOT, check=True)
        serial = (folder / "qemu-serial.full.log").read_text(errors="replace")
        need(serial.count("[GL-SCANOUT] frame=") == len(COLORS), "unreliable frame sequence")
        verify(folder)


if __name__ == "__main__":
    main()
