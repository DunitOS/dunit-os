#!/usr/bin/env python3
"""Build a real registered-clock job explicitly selected on two actual owners."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
TOOLS = Path(__file__).resolve().parents[2]
sys.path.insert(0,str(TOOLS))
from pack_initrd import pack

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--elf",type=Path,required=True)
    parser.add_argument("--out-dir",type=Path,required=True)
    args=parser.parse_args()
    subprocess.run([sys.executable,str(TOOLS/"check_userspace_elf.py"),"--arch","aarch64",args.elf],check=True)
    out=args.out_dir
    out.mkdir(parents=True,exist_ok=True)
    exe="/app/native_registered_clock"
    inp="/assets/clock-input.bin"
    (out/"root-archive.bin").write_bytes(pack([(exe,args.elf.read_bytes()),(inp,b"actual")]))
    selector=f"DUNIT-PRIVATE-STATIC-APP-1\n{exe}\n{inp}\n"
    (out/"selector.txt").write_text(selector)
    (out/"peer-selector.txt").write_text(selector)
    marker=json.loads((TOOLS/"arm64_native_call_markers.json").read_text())
    marker["run"]["ready_marker"]="[ARM-APP-PEER] same registry retired independently:"
    marker["required"] += [
        "[Green Tea] DUNITRD1 archive validated; files=2",
        "[ARM-APP-OWNER] prepared id=",
        "[ARM-APP-OWNER] retired id=",
        "Exit(0) getpid_calls=4; actual root/frame/streams/cwd retired, one-shot result",
        "[ARM-APP-CAPTURE] stdout bytes=30 hex=434c4b31",
        "[ARM-APP-CAPTURE] stderr bytes=0 hex=",
        "[ARM-APP-FD] common descriptor table: 3 authentic slot bindings retired; stale identities rejected; no Process",
        "[Green Tea] ARM private VFS static application: image=/app/native_registered_clock",
        "argc=1 mapped_heap=1 bytes=4096",
        "unsupported=0 Exit(0); actual root and streams reclaimed; returns=",
        "[ARM-APP-PEER] same registry retired independently:",
    ]
    marker["forbidden"] += ["[ARM-APP-FAIL]"]
    (out/"markers.json").write_text(json.dumps(marker,indent=2)+"\n")

if __name__=="__main__":
    main()
