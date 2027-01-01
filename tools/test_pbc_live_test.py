#!/usr/bin/env python3
"""Actual volatile package installation, execution and reboot; disposable images only."""
import argparse
import hashlib
from pathlib import Path
import tempfile

from test_preserve_install import run_case,markers
ROOT=Path(__file__).resolve().parents[1]
BASE="[DUNIT-ROOT] recovery persist=volatile reason=explicit-recovery"
SUCCESS="[PBC-LIVE] binary installed: bzip2, 4 files, 274258 bytes; volatile only"
EXIT0="/app/pbc returned code=0"
EXIT1="/app/pbc returned code=1"

def digest(path):
    with path.open("rb") as f:return hashlib.file_digest(f,"sha256").hexdigest()

def test(work,iso,accel):
    disk=work/"live.img"
    with disk.open("xb") as f:f.truncate(128*1024*1024)
    original=digest(disk)
    source="exec /app/pbc -i bzip2"
    before="exec /app/pbc run bzip2 -h"
    install="exec /app/pbc -i bzip2 --binary"
    run="exec /app/pbc  run bzip2 -h"
    dup="exec /app/pbc  -i bzip2 --binary"
    create="echo native-live-roundtrip > /tmp/pbc-input"
    compress="exec /app/pbc run bzip2 --output /tmp/pbc-compressed -- -1 -c /tmp/pbc-input"
    verify="exec /app/pbc run bzip2 -t /tmp/pbc-compressed"
    decompress="exec /app/pbc run bzip2 --output /tmp/pbc-roundtrip -- -d -c /tmp/pbc-compressed"
    cat="cat /tmp/pbc-roundtrip"
    original_cat="cat /tmp/pbc-input"
    commands=[source,before,install,run,dup,create,compress,verify,decompress,cat,original_cat]
    waits={source:["source install not available",EXIT1],before:["[PBC-LIVE] refused",EXIT1],
        install:[SUCCESS,"source build not performed",EXIT0],run:["Version 1.0.8",EXIT0],dup:["[PBC-LIVE] refused",EXIT1],
        compress:[EXIT0],verify:[EXIT0],decompress:[EXIT0],cat:["native-live-roundtrip"],original_cat:["native-live-roundtrip"]}
    run_case(work,iso,"live","pbc-live-first",markers(commands,waits,
        [BASE,"source install not available",SUCCESS,"source build not performed","Version 1.0.8",EXIT0,EXIT1,"native-live-roundtrip"],
        ["[INSTALL-PROTECTED]","[PBC] PANIC","[PROCESS-RUN] VFS handles leaked","[DUNITFS] auto-mounted"]),accel)
    assert digest(disk)==original
    run_case(work,iso,"live","pbc-live-cold",markers([before],{before:["[PBC-LIVE] refused",EXIT1]},
        [BASE,"[PBC-LIVE] refused",EXIT1],[SUCCESS,"Version 1.0.8","[INSTALL-PROTECTED]","[DUNITFS] auto-mounted"]),accel)
    assert digest(disk)==original
    print("[PBC-LIVE] volatile verified binary install, actual help/compression/roundtrip, collision, fresh reboot, scratch disk unchanged PASS",flush=True)

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--iso",type=Path,required=True)
    p.add_argument("--workdir",type=Path,default=ROOT/"build/pbc-live-proof")
    p.add_argument("--accel",choices=("tcg","kvm"),default="tcg")
    a=p.parse_args();a.workdir.mkdir(parents=True,exist_ok=True)
    work=Path(tempfile.mkdtemp(prefix="live-",dir=a.workdir.resolve()))
    test(work,a.iso.resolve(strict=True),a.accel)
