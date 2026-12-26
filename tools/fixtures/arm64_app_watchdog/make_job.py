#!/usr/bin/env python3
"""Build a real selected static app for entry-budget/timeout/gate proof."""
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
    parser.add_argument("--mode",choices=("positive","hung","cap"),required=True)
    parser.add_argument("--out-dir",type=Path,required=True)
    args=parser.parse_args()
    subprocess.run([sys.executable,str(TOOLS/"check_userspace_elf.py"),"--arch","aarch64",args.elf],check=True)
    out=args.out_dir
    out.mkdir(parents=True,exist_ok=True)
    exe="/app/entry_budget_"+args.mode
    inp="/assets/budget-input.bin"
    (out/"root-archive.bin").write_bytes(pack([(exe,args.elf.read_bytes()),(inp,b"watchdog")]))
    (out/"selector.txt").write_text(f"DUNIT-PRIVATE-STATIC-APP-1\n{exe}\n{inp}\n")
    spec=json.loads((TOOLS/"arm64_native_call_markers.json").read_text())
    spec["required"] += [
        "[Green Tea] DUNITRD1 archive validated; files=2",
        "bounded ELF files=1 PASS",
        "[ARM-APP-OWNER] prepared id=",
    ]
    if args.mode=="positive":
        spec["run"]["ready_marker"]="[Green Tea] ARM private VFS static application:"
        spec["required"] += [
            "[ARM-APP-TIMER] entries=",
            "entry_budget_ns=250000000 job_budget_ns=8000000000",
            "[ARM-APP-OWNER] retired id=",
            "[ARM-APP-CAPTURE] stdout bytes=24 hex=4c4f4e47",
            "[ARM-APP-CAPTURE] stderr bytes=0 hex=",
            "[Green Tea] ARM private VFS static application: image="+exe,
            "unsupported=0 Exit(0); actual root and streams reclaimed; returns=",
        ]
        spec["forbidden"] += ["[ARM-APP-FAIL]","[ARM-APP-ABORT]"]
    else:
        spec["run"]["ready_marker"]="[ARM-APP-ABORT] actual registry root/frame/streams/cwd/grants reclaimed"
        spec["required"] += [
            "[ARM-APP-ABORT] actual registry root/frame/streams/cwd/grants reclaimed;",
            "bytes; no exit result",
            "[ARM-APP-FAIL] bounded watchdog caught: actual IRQ" if args.mode=="hung" else "[ARM-APP-FAIL] bounded trap budget exhausted entries=128",
        ]
        spec["forbidden"] += [
            "[ARM-APP-OWNER] retired",
            "[Green Tea] ARM private VFS static application:",
            "[ARM-APP-FAIL] abort ownership baseline mismatch",
        ]
    (out/"markers.json").write_text(json.dumps(spec,indent=2)+"\n")

if __name__=="__main__":
    main()
