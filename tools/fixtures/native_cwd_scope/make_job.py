#!/usr/bin/env python3
"""Build a real private working-directory metadata qualification."""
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
    parser.add_argument("--elf", type=Path, required=True)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--x86-base", type=Path,
                        help="Existing ordinary x86 terminal root archive; omitting selects private ARM")
    args = parser.parse_args()
    arch = "x86_64" if args.x86_base else "aarch64"
    subprocess.run([sys.executable, str(TOOLS / "check_userspace_elf.py"), "--arch", arch,
                    args.elf], check=True)
    out = args.out_dir
    out.mkdir(parents=True, exist_ok=True)
    exe = "/app/native_cwd_scope"
    files = [
        (exe, args.elf.read_bytes()),
        ("/work/nested/file", b"data"), ("/work-other/file", b"outside"),
    ]
    if args.x86_base:
        from check_image_profile import read_archive
        base = read_archive(args.x86_base.read_bytes())
        if any(path in base for path, _ in files):
            raise ValueError("cwd qualification refuses to replace existing archive files")
        (out / "root-archive.bin").write_bytes(pack(list(base.items()) + files))
        marker = {
            "run": {"ready_marker": "[TERM-007] Starting main loop",
                    "cmd": ["exec /app/native_cwd_scope"]},
            "required": [
                "[TERM-007] Starting main loop",
                "[NATIVE-CWD] actual process, relative file lookup, inherited and child-only Chdir PASS",
                "[EXEC] /app/native_cwd_scope returned code=0",
                "[PROCESS-RUN] VFS handles clean",
            ],
            # Boot-smoke kernels intentionally produce contained user-fault
            # witnesses. Reject faults within the actual command serial span
            # in addition to this ordinary terminal marker contract.
            "forbidden": ["[PANIC]"],
        }
        (out / "markers.json").write_text(json.dumps(marker, indent=2) + "\n")
        return
    inp = "/assets/cwd-input.bin"
    (out / "root-archive.bin").write_bytes(pack([files[0], (inp, b"cwd123"), *files[1:]]))
    (out / "selector.txt").write_text(f"DUNIT-PRIVATE-STATIC-APP-2\n{exe}\n{inp}\n/work\n")
    marker = json.loads((TOOLS / "arm64_native_call_markers.json").read_text())
    marker["run"]["ready_marker"] = "[Green Tea] ARM private VFS static application:"
    marker["required"] += [
        "[Green Tea] DUNITRD1 archive validated; files=4",
        "[ARM-APP-FD] common descriptor table: 3 authentic slot bindings retired; stale identities rejected; no Process",
        "[ARM-APP-CWD] actual directory owner: gets=5 changes=3 final=/work; scoped metadata only, no Process",
        f"[ARM-APP-CAPTURE] stdout bytes=14 hex={b'cwd scope PASS'.hex()}",
        "[ARM-APP-CAPTURE] stderr bytes=0 hex=",
        "[Green Tea] ARM private VFS static application: image=/app/native_cwd_scope",
        "argc=1 mapped_heap=1 bytes=4096",
        "unsupported=0 Exit(0); actual root and streams reclaimed; returns="
    ]
    marker["forbidden"] += ["[ARM-APP-FAIL]"]
    (out / "markers.json").write_text(json.dumps(marker, indent=2) + "\n")

if __name__ == "__main__":
    main()
