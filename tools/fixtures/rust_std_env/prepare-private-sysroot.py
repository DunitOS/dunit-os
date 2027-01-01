#!/usr/bin/env python3
"""Build a fresh stage7 private sysroot, then apply only exact stage8 files."""
import argparse,hashlib,shutil,subprocess,sys
from pathlib import Path
HERE=Path(__file__).resolve().parent
PINS={'library/std/src/sys/env/dunit.rs': '39afb4c921e642f192929593883721bb6d716085500ad4f24ef7cccac47a52d6',
 'library/std/src/sys/env/mod.rs': 'a3c509e3e9ac5e6e970b59e140ee8027a88b479e3625240bc8bc04d4e8a2fca5',
 'library/std/src/sys/fs/dunit.rs': 'c7e66f1f0b2254c06c457a88bf38ef358a919589eaff0204a915a3288073f462',
 'library/std/src/sys/path/unix_like.rs': '8a9916e377001bc3d2b7cf09036c20553cf8ea788bb7ed68a95792048edf29ba',
 'library/std/src/sys/paths/dunit.rs': '61a5395a1eaf526e26550f803cf5fe7001c42fc174feb7c891a4870da670ab6a',
 'library/std/src/sys/paths/mod.rs': '1e1b85607320f7915033061c8033b5d38bd0aacc83e1e944800547ecbc15df11'}

p=argparse.ArgumentParser(description=__doc__)
p.add_argument("--rust-toolchain",required=True,type=Path)
p.add_argument("--overlay",required=True,type=Path,action="append")
p.add_argument("--stage7-overlay",required=True,type=Path)
p.add_argument("--stage8-overlay",required=True,type=Path)
p.add_argument("--output",required=True,type=Path)
a=p.parse_args()
actual={x.relative_to(a.stage8_overlay).as_posix() for x in a.stage8_overlay.rglob("*") if x.is_file()}
if actual!=set(PINS):raise ValueError("stage8 inventory differs")
for name,pin in PINS.items():
    if hashlib.sha256((a.stage8_overlay/name).read_bytes()).hexdigest()!=pin:raise ValueError("stage8 input differs: "+name)
command=[sys.executable,str(HERE.parent/"rust_std_fs/prepare-private-sysroot.py"),"--rust-toolchain",str(a.rust_toolchain),"--stage7-overlay",str(a.stage7_overlay),"--output",str(a.output)]
for overlay in a.overlay:command+=["--overlay",str(overlay)]
subprocess.run(command,check=True)
root=a.output/"sysroot/lib/rustlib/src/rust"
for name in PINS:
    dst=root/name;dst.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(a.stage8_overlay/name,dst)
print("stage8 private environment overlay applied")
