#!/usr/bin/env python3
"""Derive the stage-9 inherited test, preserving every still-valid assertion."""
from pathlib import Path
import hashlib
here=Path(__file__).resolve().parent
raw=(here.parent/'rust_std_command/src/main.rs').read_bytes()
assert hashlib.sha256(raw).hexdigest()=="813ff144e56df07ab2bf98b13b094f6cb99f85694dc9dc97f0dd166aaef37bd0"
old=b'    assert_eq!(cmd("never").stdout(Stdio::piped()).spawn().unwrap_err().kind(),io::ErrorKind::Unsupported);\n    assert_eq!(cmd("never").output().unwrap_err().kind(),io::ErrorKind::Unsupported);'
new=b'    assert_eq!(cmd("never").stdout(Stdio::null()).spawn().unwrap_err().kind(),io::ErrorKind::Unsupported);\n    assert_eq!(cmd("never").stdout(Stdio::from(fs::File::open(dir.join("child.txt")).unwrap())).spawn().unwrap_err().kind(),io::ErrorKind::Unsupported);'
assert raw.count(old)==1
result=raw.replace(old,new)
dest=here/'src/bin/command_regression.rs'
if dest.exists():
    assert dest.read_bytes()==result
else:
    dest.parent.mkdir(parents=True,exist_ok=True)
    dest.write_bytes(result)
print(hashlib.sha256(result).hexdigest())
