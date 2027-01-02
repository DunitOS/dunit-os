#!/usr/bin/env python3
"""Wire the exact native realpath libc patch into private restricted Rust std."""
import argparse,hashlib
from pathlib import Path
p=argparse.ArgumentParser(description=__doc__)
p.add_argument("--private",required=True,type=Path)
p.add_argument("--native-sysroot",required=True,type=Path)
a=p.parse_args()
root=a.private.resolve()
fs=root/"sysroot/lib/rustlib/src/rust/library/std/src/sys/fs/dunit.rs"
proc=root/"sysroot/lib/rustlib/src/rust/library/std/src/sys/process/dunit.rs"
link=root/"link-native.py"
sdk=a.native_sysroot.resolve()
old="36bb01fb092a7195fd007a631307e53a0e0450e1e387fd27d4db29eb4640fa9f"
# Exact clean full build of musl 6a5be666 + native realpath candidate.
new="a5d89a5389bf3b2d7bffcbb3b250ee9794ef8aa2fdf4683faf32b69e72495c9a"
pins={fs:"08181bde61365f3aad97993516cc5f02791db9c951398d1428147ba376a806ee",proc:"40e23584ae875cc1ddaec7a61b818b3ada5ac78036bc1a9495c7ab7b1269ece3",link:"112864e1cebb62e0d11d105027ca3ce5c97b071ae85eeff4d9f7307adeb9844c",sdk/"lib/libc.a":new,sdk/"lib/crt1.o":"0bf7d10e84d9503a9790717c993f6b0a3da8e664c4b95afe1ac8b1c80288f9a1",sdk/"lib/crti.o":"00741e79ec4076ba78d36f47ad34875a22d744bd587dcdf2dc40ecd898211826",sdk/"lib/crtn.o":"8ed7acba3a8365b6a7290bf6d3e220185c538961dbb1118e170d7699789d832d"}
for path,pin in pins.items():
    if hashlib.sha256(path.read_bytes()).hexdigest()!=pin:
        raise SystemExit(f"pinned input differs: {path}")
def replace(s,old,new):
    if s.count(old)!=1:raise SystemExit(f"pinned shape differs: {old}")
    return s.replace(old,new)
s=fs.read_text()
s=replace(s,"pub use crate::sys::fs::common::{Dir,ExtraHomeDirs,ExtraMediaDirs};","pub use crate::sys::fs::common::{ExtraHomeDirs,ExtraMediaDirs};")
s=replace(s,"pub fn canonicalize(_:&Path)->io::Result<PathBuf>{unsupported()}",Path(__file__).with_name("adapter.rs").read_text())
fs.write_text(s)
link.write_text(replace(link.read_text(),old,new))
