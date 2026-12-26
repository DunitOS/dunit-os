#!/usr/bin/env python3
"""Stage the actual SDK Resource Graph CLI in a disposable x86 terminal archive."""
import argparse
import json
from pathlib import Path
import subprocess
import sys

TOOLS = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(TOOLS))
from check_image_profile import read_archive
from pack_initrd import pack


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--elf", type=Path, required=True)
    parser.add_argument("--baseline-archive", type=Path, required=True)
    parser.add_argument("--out-dir", type=Path, required=True)
    args = parser.parse_args()
    subprocess.run([sys.executable, str(TOOLS / "check_userspace_elf.py"),
                    "--arch", "x86_64", str(args.elf)], check=True)
    entries = read_archive(args.baseline_archive.read_bytes())
    additions = {
        "/app/native_resource_graph": args.elf.read_bytes(),
        "/assets/resource-graph-probe.txt": b"graph",
    }
    if entries.keys() & additions.keys():
        raise ValueError("baseline contains private Resource Graph fixture names")
    entries.update(additions)
    out = args.out_dir
    out.mkdir(parents=True, exist_ok=True)
    (out / "root-archive.bin").write_bytes(pack(list(entries.items())))
    markers = {
        "run": {"ready_marker": "[TERM-007] Starting main loop",
                "cmd": ["exec /app/native_resource_graph"]},
        "required": [
            "[NATIVE-RESOURCE-GRAPH] actual File close/drop/handoff, failed creation, bounded observation, Child wait/drop and PTY-derived child; VFS handle count restored PASS",
            "[EXEC] /app/native_resource_graph returned code=0",
            "[PROCESS-RUN] VFS handles clean",
        ],
        "forbidden": ["[PANIC]", "[SDK] PANIC:", "[PROCESS-RUN] VFS handle leak"],
    }
    (out / "markers.json").write_text(json.dumps(markers, indent=2) + "\n")


if __name__ == "__main__":
    main()
