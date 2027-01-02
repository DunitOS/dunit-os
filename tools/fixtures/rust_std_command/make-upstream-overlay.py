#!/usr/bin/env python3
"""Stage 9: native inherited-stdio process spawning on explicit Dunit target."""
import argparse,hashlib
from pathlib import Path
HERE=Path(__file__).resolve().parent
SYS=Path("library/std/src/sys/process")
PINS={"mod.rs":"221a4c3a8d09eb9412927d2ddcf47ffd984835fd66cc65467d64bedeacd75438",
      "unsupported.rs":"1eb6c097ab55ffd8e0ace7d30c4792394d89054d4482e52241a0329771135b0d",
      "env.rs":"7f3844cdb47f284e399161b65d05ae314a6764a566e9ef46733762704418ae69"}
def check(p,pin):
    b=p.read_bytes()
    if hashlib.sha256(b).hexdigest()!=pin:raise ValueError("pinned input differs: "+str(p))
    return b.decode()
def once(s,old,new):
    if s.count(old)!=1:raise ValueError("selector shape differs: "+old)
    return s.replace(old,new)
def block(s,start,end,body):
    if s.count(start)!=1 or s.count(end)!=1:raise ValueError("pinned block shape")
    a=s.index(start);b=s.index(end,a)
    return s[:a]+body+s[b:]
def fragment(name):return (HERE/"upstream"/name).read_text()
p=argparse.ArgumentParser(description=__doc__);p.add_argument("--rust-src",required=True,type=Path);p.add_argument("--output",required=True,type=Path);a=p.parse_args()
raw={n:check(a.rust_src/SYS/n,pin) for n,pin in PINS.items()}
mod=once(raw["mod.rs"],"cfg_select! {\n",'cfg_select! {\n    target_os = "dunit" => {\n        mod dunit;\n        use dunit as imp;\n    }\n')
imp=once(raw["unsupported.rs"],"use crate::{fmt, io};","""use crate::{fmt, io};
use core::{ffi::{c_char,c_int,c_void},mem::MaybeUninit,ptr};
use crate::ffi::CString;
use crate::sys::{pal::dunit_abi as native,path::with_dunit_path};
""")
imp=once(imp,"_default: Stdio,\n        _needs_stdin: bool,", "default: Stdio,\n        needs_stdin: bool,")
imp=once(imp,"    ) -> io::Result<(Process, StdioPipes)> {\n        unsupported()\n    }","    ) -> io::Result<(Process, StdioPipes)> {\n"+fragment("spawn.rs")+"    }")
imp=block(imp,"#[derive(PartialEq, Eq, Clone, Copy, Debug, Default)]\npub struct ExitStatus();","#[derive(PartialEq, Eq, Clone, Copy, Debug)]\npub struct ExitCode",fragment("exit-status.rs"))
imp=block(imp,"pub struct Process(!);","pub struct CommandArgs<'a>",fragment("process.rs"))
imp=once(imp,'    panic!("no pids on this platform")','    let p=unsafe{c_getpid()};\n    if p<=0{rtabort!("Dunit getpid returned invalid native PID")}\n    p as u32')
imp+="\n"+fragment("native-process.rs")
a.output.mkdir(parents=True,exist_ok=False)
for n,s in {"mod.rs":mod,"dunit.rs":imp}.items():
    out=a.output/SYS/n;out.parent.mkdir(parents=True,exist_ok=True);out.write_text(s)
    print(hashlib.sha256(s.encode()).hexdigest(),n)
