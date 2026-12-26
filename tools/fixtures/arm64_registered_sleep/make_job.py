#!/usr/bin/env python3
"""Build two actual static-app selectors for independent Sleep owners."""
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
    out=args.out_dir
    out.mkdir(parents=True,exist_ok=True)
    exe="/app/registered_sleep"
    inp="/assets/sleep-input.bin"
    (out/"root-archive.bin").write_bytes(pack([(exe,args.elf.read_bytes()),(inp,b"sleep!")]))
    selector=f"DUNIT-PRIVATE-STATIC-APP-1\n{exe}\n{inp}\n"
    (out/"selector.txt").write_text(selector)
    (out/"peer-selector.txt").write_text(selector)
    spec=json.loads((TOOLS/"arm64_native_call_markers.json").read_text())
    spec["run"]["ready_marker"]="[ARM-APP-PEER] same registry retired independently:"
    spec["required"] += [
        "[Green Tea] DUNITRD1 archive validated; files=2",
        "[ARM-APP-OWNER] prepared id=",
        "[ARM-APP-SLEEP] blocked id=",
        "[ARM-APP-SLEEP] woke id=",
        "requested_ms=500",
        "actual GIC ACK/EOI, stale/duplicate wake rejected",
        "zero=1 blocked=3 wakes=3 rejected=2 IRQs=3; actual owner transitions, no scheduler",
        "[ARM-APP-TIMER] entries=",
        "[ARM-APP-OWNER] retired id=",
        "Exit(0) getpid_calls=4; actual root/frame/streams/cwd retired, one-shot result",
        "[ARM-APP-CAPTURE] stdout bytes=38 hex=534c4550",
        "[ARM-APP-CAPTURE] stderr bytes=0 hex=",
        "[Green Tea] ARM private VFS static application: image="+exe,
        "unsupported=0 Exit(0); actual root and streams reclaimed; returns=",
        "[ARM-APP-PEER] same registry retired independently:",
    ]
    spec["forbidden"] += ["[ARM-APP-FAIL]","[ARM-APP-ABORT]"]
    (out/"markers.json").write_text(json.dumps(spec,indent=2)+"\n")

if __name__=="__main__": main()
