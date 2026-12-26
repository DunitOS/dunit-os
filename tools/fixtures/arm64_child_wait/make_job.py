#!/usr/bin/env python3
"""Build a real immutable VFS parent/child qualification job."""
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
    parser.add_argument("--parent",type=Path,required=True)
    parser.add_argument("--child",type=Path,required=True)
    parser.add_argument("--out-dir",type=Path,required=True)
    args=parser.parse_args()
    for elf in [args.parent,args.child]:
        subprocess.run([sys.executable,str(TOOLS/"check_userspace_elf.py"),"--arch","aarch64",elf],check=True)
    out=args.out_dir
    out.mkdir(parents=True,exist_ok=True)
    parent="/app/native_wait_parent"
    child="/app/native_wait_child"
    inp="/assets/wait-input.bin"
    (out/"root-archive.bin").write_bytes(pack([(parent,args.parent.read_bytes()),(child,args.child.read_bytes()),(inp,b"wait!")]))
    (out/"selector.txt").write_text(f"DUNIT-PRIVATE-STATIC-APP-1\n{parent}\n{inp}\n")
    (out/"child-selector.txt").write_text(f"DUNIT-PRIVATE-STATIC-APP-1\n{child}\n{inp}\n")
    spec=json.loads((TOOLS/"arm64_native_call_markers.json").read_text())
    spec["run"]["ready_marker"]="[Green Tea] ARM private child wait:"
    spec["required"] += [
        "[Green Tea] DUNITRD1 archive validated; files=3",
        "bounded ELF files=2 PASS",
        "[ARM-WAIT-OWNER] prepared parent=",
        "role=child Exit(37); actual root/frame/streams/cwd released, status retained",
        "[ARM-WAIT-EFAULT] parent=",
        "terminal result retained",
        "[ARM-WAIT-RESULT] parent=",
        "kind=0 code=37; copied checked status before exact consume",
        "[ARM-APP-CAPTURE] stdout bytes=13 hex=43484c44",
        "[ARM-APP-CAPTURE] stdout bytes=25 hex=5041524e",
        "[ARM-APP-CAPTURE] stderr bytes=0 hex=",
        "role=parent Exit(0); actual root/frame/streams/cwd released, status retained",
        "[Green Tea] ARM private child wait:",
        "exact consumed=1 status=0/37; actual owner resources reclaimed, no Spawn or scheduler",
    ]
    spec["forbidden"] += ["[ARM-WAIT-FAIL]","[ARM-APP-FAIL]"]
    (out/"markers.json").write_text(json.dumps(spec,indent=2)+"\n")

if __name__=="__main__":
    main()
