#!/usr/bin/env python3
"""Stage actual native append fixture into an authorized x86 test archive."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
TOOLS = Path(__file__).resolve().parents[2]
sys.path.insert(0,str(TOOLS))
from check_image_profile import read_archive
from pack_initrd import pack

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--elf",type=Path,required=True)
    parser.add_argument("--baseline-archive",type=Path,required=True)
    parser.add_argument("--out-dir",type=Path,required=True)
    args=parser.parse_args()
    subprocess.run([sys.executable,str(TOOLS/"check_userspace_elf.py"),"--arch","x86_64",args.elf],check=True)
    entries=read_archive(args.baseline_archive.read_bytes())
    for name,payload in [
        ("/app/native_append_atomic",args.elf.read_bytes()),
        ("/assets/append-immutable",b"0123456789"),
    ]:
        if name in entries:
            raise ValueError(f"baseline contains private fixture name {name}")
        entries[name]=payload
    out=args.out_dir
    out.mkdir(parents=True,exist_ok=True)
    (out/"root-archive.bin").write_bytes(pack(list(entries.items())))
    before={
        "run":{"ready_marker":"[TERM-007] Starting main loop",
               "cmd":["exec /app/native_append_atomic","exec /app/native_append_atomic cap-only"]},
        "required":["[EXEC] /app/native_append_atomic returned code=203",
                    "[EXEC] /app/native_append_atomic returned code=211",
                    "[PROCESS-RUN] VFS handles clean"],
        "forbidden":["[PANIC]","[NATIVE-APPEND] immutable/EFBIG failure kept shared cursor"],
    }
    final={
        "run":{"ready_marker":"[TERM-007] Starting main loop",
               "cmd":["exec /app/native_append_atomic","exec /app/waitset_test"]},
        "required":["[NATIVE-APPEND] immutable/EFBIG failure kept shared cursor, actual append/rename/unlink/device cleanup OK",
                    "[EXEC] /app/native_append_atomic returned code=0",
                    "[PROCESS-RUN] VFS handles clean",
                    "[PROCESS-RESOURCES] detach, dup, rollback, kill EOF/cap close before wait OK",
                    "[FD-RETIREMENT] final PTY/cap drops, fd errors and wake reentry after unlock OK"],
        "forbidden":["[PANIC]","[PROCESS-RESOURCES] FAIL"],
    }
    wait=json.loads((TOOLS/"waitset_markers.json").read_text())
    final["required"]+=wait["required"]
    final["forbidden"]+=wait["forbidden"]
    (out/"before-markers.json").write_text(json.dumps(before,indent=2)+"\n")
    (out/"markers.json").write_text(json.dumps(final,indent=2)+"\n")

if __name__=="__main__":
    main()
