#!/usr/bin/env python3
"""Build a fresh stage8 private sysroot, then apply only exact stage9 files."""
import argparse,hashlib,shutil,subprocess,sys
from pathlib import Path
HERE=Path(__file__).resolve().parent
PINS={'library/std/src/sys/process/dunit.rs': 'a5b3dfa99147eababa4cdc1bf7086c7814d28b12b49efc8bf19fbda550366692',
 'library/std/src/sys/process/mod.rs': 'f7845e34a4ff09644d12c55d2023dc7469defbf2e5bd448a8ded6125d7ec729c'}

p=argparse.ArgumentParser(description=__doc__)
p.add_argument("--rust-toolchain",required=True,type=Path)
p.add_argument("--overlay",required=True,type=Path,action="append")
p.add_argument("--stage7-overlay",required=True,type=Path)
p.add_argument("--stage8-overlay",required=True,type=Path)
p.add_argument("--stage9-overlay",required=True,type=Path)
p.add_argument("--output",required=True,type=Path)
a=p.parse_args()
actual={x.relative_to(a.stage9_overlay).as_posix() for x in a.stage9_overlay.rglob("*") if x.is_file()}
if actual!=set(PINS):raise ValueError("stage9 inventory differs")
for name,pin in PINS.items():
    if hashlib.sha256((a.stage9_overlay/name).read_bytes()).hexdigest()!=pin:raise ValueError("stage9 input differs: "+name)
command=[sys.executable,str(HERE.parent/"rust_std_env/prepare-private-sysroot.py"),"--rust-toolchain",str(a.rust_toolchain),"--stage7-overlay",str(a.stage7_overlay),"--stage8-overlay",str(a.stage8_overlay),"--output",str(a.output)]
for overlay in a.overlay:command+=["--overlay",str(overlay)]
subprocess.run(command,check=True)
root=a.output/"sysroot/lib/rustlib/src/rust"
for name in PINS:
    dst=root/name;dst.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(a.stage9_overlay/name,dst)
print("stage9 private process overlay applied")
