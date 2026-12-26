#!/usr/bin/env python3
"""Build a real redirected-FD qualification selected from an immutable archive."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
TOOLS=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(TOOLS))
from pack_initrd import pack

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--elf",type=Path,required=True)
    parser.add_argument("--out-dir",type=Path,required=True)
    args=parser.parse_args()
    subprocess.run([sys.executable,str(TOOLS/"check_userspace_elf.py"),"--arch","aarch64",args.elf],check=True)
    out=args.out_dir;out.mkdir(parents=True,exist_ok=True)
    exe="/app/descriptor_scope";inp="/assets/descriptor-input.bin"
    (out/"root-archive.bin").write_bytes(pack([(exe,args.elf.read_bytes()),(inp,b"fd123")]))
    (out/"selector.txt").write_text(f"DUNIT-PRIVATE-STATIC-APP-1\n{exe}\n{inp}\n")
    marker=json.loads((TOOLS/"arm64_native_call_markers.json").read_text())
    marker["run"]["ready_marker"]="[Green Tea] ARM private VFS static application:"
    marker["required"] += [
        "[Green Tea] DUNITRD1 archive validated; files=2",
        "bounded ELF files=1 PASS",
        "[Green Tea] ARM EL0 common runnable queue: 5 external fixtures; FIFO, stale generation rejected, retired; no scheduler",
        "[ARM-APP-FD] common descriptor table: 3 authentic slot bindings retired; stale identities rejected; no Process",
        f"[ARM-APP-CAPTURE] stdout bytes=5 hex={b'fd123'.hex()}",
        f"[ARM-APP-CAPTURE] stderr bytes=15 hex={b'separate stderr'.hex()}",
        "[Green Tea] ARM private VFS static application: image=/app/descriptor_scope",
        "argc=1 mapped_heap=1 bytes=4096",
        "unsupported=0 Exit(0); actual root and streams reclaimed; returns="
    ]
    marker["forbidden"] += ["[ARM-APP-FAIL]"]
    (out/"markers.json").write_text(json.dumps(marker,indent=2)+"\n")
if __name__=="__main__":
    main()
