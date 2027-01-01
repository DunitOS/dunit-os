#!/usr/bin/env python3
"""Stage7: add explicit Dunit filesystem selector and path-root handling."""
import argparse,hashlib
from pathlib import Path
HERE=Path(__file__).resolve().parent
SYS=Path("library/std/src/sys")
PINS={"fs/mod.rs":"c6dc7b1a82ff4cf173de412c6b4eb2f390d5edd4e8a81b0a72e8dd0523eeb0fa",
      "fs/unsupported.rs":"c9e9db7eae909efa9acb821650ab4bd3c5d75a6afb3c9c9211f567f7361cbae6",
      "path/unix_like.rs":"cd58e4847a6e80861662dd12ea5a949255598b9be9b173bc7c0dce86bdec229d"}
def check(path,pin):
    b=path.read_bytes()
    if hashlib.sha256(b).hexdigest()!=pin:raise ValueError("pinned upstream input differs: "+str(path))
    return b
def once(s,old,new):
    if s.count(old)!=1:raise ValueError("selector shape")
    return s.replace(old,new)
p=argparse.ArgumentParser(description=__doc__);p.add_argument("--rust-src",required=True,type=Path);p.add_argument("--output",required=True,type=Path);a=p.parse_args()
raw={n:check(a.rust_src/SYS/n,pin).decode() for n,pin in PINS.items()}
mod=once(raw["fs/mod.rs"],"cfg_select! {\n","cfg_select! {\n    target_os = \"dunit\" => {\n        mod dunit;\n        use dunit as imp;\n    }\n")
path=once(raw["path/unix_like.rs"],'        target_os = "motor"\n    )) {','        target_os = "motor",\n        target_os = "dunit"\n    )) {')
a.output.mkdir(parents=True,exist_ok=False)
files={"fs/mod.rs":mod.encode(),"path/unix_like.rs":path.encode(),"fs/dunit.rs":(HERE/"upstream"/SYS/"fs/dunit.rs").read_bytes()}
for n,b in files.items():
    out=a.output/SYS/n;out.parent.mkdir(parents=True,exist_ok=True);out.write_bytes(b)
    print(hashlib.sha256(b).hexdigest(),n)
