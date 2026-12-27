#!/usr/bin/env python3
"""Select the genuine native dufetch ELF in a private diagnostic boot job."""
import argparse
import json
from pathlib import Path
import subprocess
import sys

TOOLS = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(TOOLS))
from pack_initrd import pack

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dufetch", required=True, type=Path)
    parser.add_argument("--out-dir", required=True, type=Path)
    args = parser.parse_args()
    subprocess.run([sys.executable, str(TOOLS/"check_userspace_elf.py"),
                    "--arch", "aarch64", str(args.dufetch)], check=True)
    root = args.out_dir
    root.mkdir(exist_ok=True, parents=True)
    # The existing private runner still owns a real read-only stdin;
    # the diagnostic must not use it to qualify.
    input_path = "/assets/diagnostic-unused-input.txt"
    entries = [("/app/dufetch", args.dufetch.read_bytes()), (input_path, b"unused\n")]
    (root/"root-archive.bin").write_bytes(pack(entries))
    (root/"selector.txt").write_text(f"DUNIT-PRIVATE-DIAGNOSTIC-1\n/app/dufetch\n{input_path}\n")
    markers = json.loads((TOOLS/"arm64_native_call_markers.json").read_text())
    markers["run"]["ready_marker"] = "[Green Tea] ARM private VFS diagnostic:"
    markers["required"] += [
        "[Green Tea] DUNITRD1 archive validated; files=2",
        "[Green Tea] ARM EL0 common runnable queue: 5 external fixtures; FIFO, stale generation rejected, retired; no scheduler",
        "[ARM-APP-PMM] root frames reclaimed;",
        "[ARM-APP-FD] common descriptor table: 3 authentic slot bindings retired;",
        "[ARM-APP-CAPTURE] stderr bytes=0 hex=",
        "[ARM-APP-DIAGNOSTIC-CLOCK] before_ns=",
        "[Green Tea] ARM private VFS diagnostic: image=/app/dufetch",
        "stats_ENOSYS=1 framebuffer_ENOSYS=1 monotonic=1 pid=1 cwd=1 unexpected=0 Exit(0); actual root and streams reclaimed;",
    ]
    markers["forbidden"] += ["[ARM-APP-FAIL]", "[Green Tea] ARM private VFS static application:"]
    (root/"markers.json").write_text(json.dumps(markers, indent=2)+"\n")
    # Identical private modules under the ordinary kernel still do not enter EL0.
    default = json.loads((TOOLS/"arm64_boot_markers.json").read_text())
    default["required"] += ["[Green Tea] DUNITRD1 archive validated; files=2"]
    default["forbidden"] += [
        "[ARM-APP-OWNER]", "[ARM-APP-CAPTURE]", "[ARM-APP-DIAGNOSTIC-CLOCK]",
        "[Green Tea] ARM private VFS diagnostic:", "[Green Tea] ARM EL0 fixture proof:",
    ]
    (root/"default-markers.json").write_text(json.dumps(default, indent=2)+"\n")

if __name__ == "__main__":
    main()
