#!/usr/bin/env python3
"""Build two actual scoped local WaitSet owners with a single V3 file grant."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
TOOLS=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(TOOLS))
from pack_initrd import pack

def main():
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--elf',type=Path,required=True);p.add_argument('--out-dir',type=Path,required=True);args=p.parse_args()
    subprocess.run([sys.executable,str(TOOLS/'check_userspace_elf.py'),'--arch','aarch64',args.elf],check=True)
    exe='/app/registered_wait_set';inp='/assets/wait-input.bin';out=args.out_dir;out.mkdir(parents=True,exist_ok=True)
    (out/'root-archive.bin').write_bytes(pack([(exe,args.elf.read_bytes()),(inp,b'stdin!'),('/work/data',b'0123456789ABCDEF'),('/outside/data',b'denied')]))
    selector=f'DUNIT-PRIVATE-STATIC-APP-3\n{exe}\n{inp}\n/work\n/work/data\n'
    (out/'selector.txt').write_text(selector);(out/'peer-selector.txt').write_text(selector)
    m=json.loads((TOOLS/'arm64_native_call_markers.json').read_text());m['run']['ready_marker']='[ARM-APP-PEER] same registry retired independently:'
    m['required'] += ['[ARM-APP-OWNER] prepared id=','[ARM-APP-WAITSET] blocked id=','[ARM-APP-WAITSET] woke id=','exact snapshot checked result/copy before Ready, actual GIC ACK/EOI','[ARM-APP-WAITSET-SUMMARY] id=','immediate=5 blocked=3 wakes=3 rejected=12 IRQs=3; private local descriptors/timer, no Process','zero=1 blocked=1 wakes=1 rejected=0 IRQs=1; actual owner transitions, no scheduler','[ARM-APP-GRANT] actual file opens=2 explicit closes=1 reclaimed=1 reused=1; pinned backend anchor retired, no global FD authority','[ARM-APP-CAPTURE] stdout bytes=62 hex=57414954','[ARM-APP-OWNER] retired id=','Exit(0) getpid_calls=2; actual root/frame/streams/cwd retired, one-shot result','unsupported=0 Exit(0); actual root and streams reclaimed; returns=','[ARM-WAIT-PROOF] attempt=','[ARM-APP-PEER] same registry retired independently:']
    m['forbidden'] += ['[ARM-APP-FAIL]','[ARM-APP-ABORT]','[ARM-WAIT-FAIL]'];(out/'markers.json').write_text(json.dumps(m,indent=2)+'\n')
if __name__=='__main__':main()
