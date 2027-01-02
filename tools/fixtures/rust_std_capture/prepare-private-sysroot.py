#!/usr/bin/env python3
"""Build a fresh stage9 private sysroot, then apply only exact stage10 files."""
import argparse,hashlib,shutil,subprocess,sys
from pathlib import Path
HERE=Path(__file__).resolve().parent
PINS={'library/std/src/process.rs': 'b137bb84f482915ffbc24834d3f4564925cdea05ad878d73318f42c7bded25b1',
 'library/std/src/sys/pipe/dunit.rs': '56b0430976afd33e075ea6f58399e29c62ddbd61a7c0aa962526dc01853f9a90',
 'library/std/src/sys/pipe/mod.rs': '82920fea6d2a3a8a03b56e877a6c1dc3b8597e4920851024eec20cf66b5d5be1',
 'library/std/src/sys/process/dunit.rs': 'f0dcf252fa5a13d1dca7a3ed61fe0ac7245511bec682016303f177be84be1e56',
 'library/std/src/sys/process/mod.rs': '547d52405724f6d657337bf55794284544fb96cdbf780c88555b0ca51db580af'}

p=argparse.ArgumentParser(description=__doc__)
p.add_argument("--rust-toolchain",required=True,type=Path)
p.add_argument("--overlay",required=True,type=Path,action="append")
p.add_argument("--stage7-overlay",required=True,type=Path)
p.add_argument("--stage8-overlay",required=True,type=Path)
p.add_argument("--stage9-overlay",required=True,type=Path)
p.add_argument("--stage10-overlay",required=True,type=Path)
p.add_argument("--output",required=True,type=Path)
a=p.parse_args()
actual={x.relative_to(a.stage10_overlay).as_posix() for x in a.stage10_overlay.rglob("*") if x.is_file()}
if actual!=set(PINS):raise ValueError("stage10 inventory differs")
for name,pin in PINS.items():
    if hashlib.sha256((a.stage10_overlay/name).read_bytes()).hexdigest()!=pin:raise ValueError("stage10 input differs: "+name)
command=[sys.executable,str(HERE.parent/"rust_std_command/prepare-private-sysroot.py"),"--rust-toolchain",str(a.rust_toolchain),"--stage7-overlay",str(a.stage7_overlay),"--stage8-overlay",str(a.stage8_overlay),"--stage9-overlay",str(a.stage9_overlay),"--output",str(a.output)]
for overlay in a.overlay:command+=["--overlay",str(overlay)]
subprocess.run(command,check=True)
root=a.output/"sysroot/lib/rustlib/src/rust"
for name in PINS:
    dst=root/name;dst.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(a.stage10_overlay/name,dst)
print("stage10 private capture overlay applied")
