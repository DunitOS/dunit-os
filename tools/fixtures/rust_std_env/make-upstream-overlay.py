#!/usr/bin/env python3
"""Stage 8: explicit native Dunit current directory and libc environment."""
import argparse,hashlib
from pathlib import Path
HERE=Path(__file__).resolve().parent
SYS=Path("library/std/src/sys")
UPSTREAM={
    "env/mod.rs":"475e3bf3bb6d122b841bee51ee57defa6cc67af2a085c9de88e8f180f6a76933",
    "env/common.rs":"c509f6e86d3c6bbb83d69aa227e0a7611b1647fa39b696095417da70ba3e17c6",
    "paths/mod.rs":"296dba07d442530393e7c3c62c528ba91a79ab229d050cca0065f77d51169d7c",
    "paths/unsupported.rs":"565ff525935200f521e1e18f6fc1a455c754895c5bfb02dd01a5292893d7ac83",
}
STAGE7={
    "path/unix_like.rs":"cefc0bbd1b899559ca79c111cd5016fc7327e86d6c54601e605b6a29af87d992",
    "fs/dunit.rs":"87f364f963a013c9cad5248f6969c5a0e418fa9789608269751d627ce69dc061",
}
def check(p,pin):
    b=p.read_bytes()
    if hashlib.sha256(b).hexdigest()!=pin:raise ValueError("pinned input differs: "+str(p))
    return b.decode()
def once(s,old,new):
    if s.count(old)!=1:raise ValueError("selector shape differs: "+old)
    return s.replace(old,new)
p=argparse.ArgumentParser(description=__doc__)
p.add_argument("--rust-src",required=True,type=Path)
p.add_argument("--stage7-overlay",required=True,type=Path)
p.add_argument("--output",required=True,type=Path)
a=p.parse_args()
raw={n:check(a.rust_src/SYS/n,pin) for n,pin in UPSTREAM.items()}
old={n:check(a.stage7_overlay/SYS/n,pin) for n,pin in STAGE7.items()}
env=once(raw["env/mod.rs"],'    target_family = "unix",','    target_family = "unix",\n    target_os = "dunit",')
env=once(env,"cfg_select! {\n",'cfg_select! {\n    target_os = "dunit" => {\n        mod dunit;\n        pub use dunit::*;\n    }\n')
paths=once(raw["paths/mod.rs"],"cfg_select! {\n",'''cfg_select! {
    target_os = "dunit" => {
        mod dunit;
        #[expect(dead_code)]
        mod unsupported;
        mod imp {
            pub use super::dunit::{chdir, getcwd};
            pub use super::unsupported::{
                JoinPathsError, SplitPaths, SplitPathsRef, current_exe, home_dir, join_paths,
                split_paths, split_paths_ref, temp_dir,
            };
        }
    }
''')
# Keep a single Dunit path validation routine, exactly the prior stage's rules.
fs=old["fs/dunit.rs"]
start=fs.index("fn path<T>(")
end=fs.index("#[derive(Clone,Debug)]",start)
path=fs[start:end]
path=once(path,"fn path<T>","#[cfg(target_os = \"dunit\")]\npub(crate) fn with_dunit_path<T>")
path=once(path,"&CStr","&crate::ffi::CStr")
path=once(path,"MAX_PATH","DUNIT_MAX_PATH")
path=once(path,"Err(bad())","Err(io::Error::from_raw_os_error(22))")
path=once(path,"run_path_with_cstr(p,f)","crate::sys::helpers::run_path_with_cstr(p,f)")
path=old["path/unix_like.rs"]+'\n#[cfg(target_os = "dunit")]\npub(crate) const DUNIT_MAX_PATH:usize=256;\n'+path
fs=fs[:start]+fs[end:]
fs=once(fs,"const MAX_PATH:usize=256;\n","")
fs=once(fs,"ffi::{CStr,OsString}","ffi::OsString")
fs=once(fs,"helpers::run_path_with_cstr","path::with_dunit_path as path")
files={"env/mod.rs":env,"paths/mod.rs":paths,"path/unix_like.rs":path,"fs/dunit.rs":fs}
for name in ("env/dunit.rs","paths/dunit.rs"):
    files[name]=(HERE/"upstream"/SYS/name).read_text()
a.output.mkdir(parents=True,exist_ok=False)
for n,s in files.items():
    out=a.output/SYS/n;out.parent.mkdir(parents=True,exist_ok=True);out.write_text(s)
    print(hashlib.sha256(s.encode()).hexdigest(),n)
