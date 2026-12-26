#!/usr/bin/env python3
"""Build a private actual Minimal static application job using real package ELFs."""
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
    parser.add_argument("--apps-root", type=Path, required=True)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--with-vm-fault", action="store_true", help="Require existing independent VM fault/pin proof too")
    args = parser.parse_args()
    programs = subprocess.check_output(
        [sys.executable, str(TOOLS / "image_profile.py"), "minimal", "--field", "programs"],
        text=True,
    ).split()
    if "calc" not in programs:
        parser.error("current Minimal profile does not include calc")
    files = [args.apps_root / n for n in programs]
    subprocess.run([sys.executable, str(TOOLS / "check_userspace_elf.py"), "--arch", "aarch64", *files], check=True)

    # Workload input and independent expected transcript live in the host
    # fixture only, not the kernel. These are actual redirected process data.
    commands = b"17 * 23\n81 / 9\n6 - 19\n7 / 0\nhello\nexit\n"
    expected = (
        "calc: enter expressions like 2+2 or 7 * 3\n"
        "calc: type exit to quit, Ctrl+C interrupts while waiting\n"
        f"calc> {17*23}\n"
        f"calc> {81//9}\n"
        f"calc> {6-19}\n"
        "calc> calc: division by zero\n"
        "calc> calc: expected number\n"
        "calc> calc: bye\n"
    ).encode()
    input_path = "/assets/private-static-input.txt"
    entries = [(f"/app/{p.name}", p.read_bytes()) for p in files]
    entries.append((input_path, commands))
    out = args.out_dir
    out.mkdir(parents=True, exist_ok=True)
    (out / "root-archive.bin").write_bytes(pack(entries))
    (out / "selector.txt").write_text(f"DUNIT-PRIVATE-STATIC-APP-1\n/app/calc\n{input_path}\n")
    (out / "expected-stdout.txt").write_bytes(expected)
    (out / "input.txt").write_bytes(commands)
    marker = json.loads((TOOLS/"arm64_native_call_markers.json").read_text())
    marker["run"]["ready_marker"] = "[Green Tea] ARM private VFS static application:"
    marker["required"] += [
        f"[Green Tea] DUNITRD1 archive validated; files={len(entries)}",
        f"bounded ELF files={len(files)} PASS",
        "[Green Tea] ARM EL0 common runnable queue: 5 external fixtures; FIFO, stale generation rejected, retired; no scheduler",
        f"[ARM-APP-CAPTURE] stdout bytes={len(expected)} hex={expected.hex()}",
        "[ARM-APP-CAPTURE] stderr bytes=0 hex=",
        "[ARM-APP-FD] common descriptor table: 3 authentic slot bindings retired; stale identities rejected; no Process",
        "[Green Tea] ARM private VFS static application: image=/app/calc",
        "argc=1 mapped_heap=",
        "unsupported=0 Exit(0); actual root and streams reclaimed; returns="
    ]
    marker["forbidden"] += ["[ARM-APP-FAIL]"]
    if args.with_vm_fault:
        vm = json.loads((TOOLS/"arm64_el0_vm_fault_markers.json").read_text())
        for key in ["required", "forbidden"]:
            marker[key] = list(dict.fromkeys(marker[key] + vm[key]))
    (out / "markers.json").write_text(json.dumps(marker, indent=2) + "\n")

if __name__ == "__main__":
    main()
