#!/usr/bin/env python3
"""Add the native directory adapter to the exact private stage-10 sysroot."""
import argparse
import hashlib
from pathlib import Path

p = argparse.ArgumentParser(description=__doc__)
p.add_argument("--private", required=True, type=Path)
p.add_argument("--native-sysroot", required=True, type=Path)
a = p.parse_args()
root = a.private.resolve()
sysroot = a.native_sysroot.resolve()
fs = root / "sysroot/lib/rustlib/src/rust/library/std/src/sys/fs/dunit.rs"
link = root / "link-native.py"
old_sdk = "4c018503f82c25b84898206260c2347ff4b5e54f61a284d550953e2e30b3a138"
# Exact clean full build of musl ecf96b8b + dirent candidate, GCC host.
new_sdk = "36bb01fb092a7195fd007a631307e53a0e0450e1e387fd27d4db29eb4640fa9f"
pins = {
    fs: "c7e66f1f0b2254c06c457a88bf38ef358a919589eaff0204a915a3288073f462",
    link: "7aae701bc49b357e62505a268e3c45444cd87e4bb181bac685284e02a2162500",
    sysroot / "lib/libc.a": new_sdk,
    sysroot / "lib/crt1.o": "0bf7d10e84d9503a9790717c993f6b0a3da8e664c4b95afe1ac8b1c80288f9a1",
    sysroot / "lib/crti.o": "00741e79ec4076ba78d36f47ad34875a22d744bd587dcdf2dc40ecd898211826",
    sysroot / "lib/crtn.o": "8ed7acba3a8365b6a7290bf6d3e220185c538961dbb1118e170d7699789d832d",
}
for path, digest in pins.items():
    if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
        raise SystemExit(f"pinned input differs: {path}")
s = fs.read_text()
start = s.index("pub struct ReadDir(!);")
end = s.index("pub fn rename(", start)
fragment = Path(__file__).with_name("directory.rs").read_text()
fs.write_text(s[:start] + fragment + s[end:])
s = link.read_text()
if s.count(old_sdk) != 1:
    raise SystemExit("stage-10 native archive pin differs")
link.write_text(s.replace(old_sdk, new_sdk))
