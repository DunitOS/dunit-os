#!/usr/bin/env python3
"""Build a fresh stage6 private sysroot, then apply only exact stage7 files."""
import argparse,hashlib,shutil,subprocess,sys
from pathlib import Path
HERE=Path(__file__).resolve().parent
PINS={
"library/std/src/sys/fs/mod.rs":"1485ba5d26321c38ccad92aef05b31508d6f03ec4090f12e4f3324b22bc8b990",
"library/std/src/sys/path/unix_like.rs":"cefc0bbd1b899559ca79c111cd5016fc7327e86d6c54601e605b6a29af87d992",
"library/std/src/sys/fs/dunit.rs":"87f364f963a013c9cad5248f6969c5a0e418fa9789608269751d627ce69dc061",
}
p=argparse.ArgumentParser(description=__doc__);p.add_argument("--rust-toolchain",required=True,type=Path);p.add_argument("--overlay",required=True,type=Path,action="append");p.add_argument("--stage7-overlay",required=True,type=Path);p.add_argument("--output",required=True,type=Path);a=p.parse_args()
actual={x.relative_to(a.stage7_overlay).as_posix() for x in a.stage7_overlay.rglob("*") if x.is_file()}
if actual!=set(PINS):raise ValueError("stage7 inventory differs")
for name,pin in PINS.items():
    if hashlib.sha256((a.stage7_overlay/name).read_bytes()).hexdigest()!=pin:raise ValueError("stage7 input differs")
command=[sys.executable,str(HERE.parent/"rust_std_public/prepare-private-sysroot.py"),"--rust-toolchain",str(a.rust_toolchain),"--output",str(a.output)]
for overlay in a.overlay:command+=["--overlay",str(overlay)]
subprocess.run(command,check=True)
root=a.output/"sysroot/lib/rustlib/src/rust"
for name in PINS:
    dst=root/name;dst.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(a.stage7_overlay/name,dst)
print("stage7 private filesystem overlay applied")
