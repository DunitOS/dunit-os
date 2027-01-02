#!/usr/bin/env python3
"""Preserve previous regression sources, deriving only newly supported stdio cases."""
import hashlib
from pathlib import Path
here=Path(__file__).resolve().parent
prior=here.parent/"rust_std_command_path/src/bin"
pins={"capture_regression.rs":"f6fe8576c63c67a3dc7170146772177400751887a546a93bd71e0b5c9f3c13c2","command_regression.rs":"95119aed87808c8635f5fb948fee347d9cbf8015fb443632aad18c0f6521cfbd"}
for name,pin in pins.items():
    raw=(prior/name).read_bytes()
    if hashlib.sha256(raw).hexdigest()!=pin:raise SystemExit(f"previous proof differs: {name}")
    old=b'stdout(Stdio::null()).spawn().unwrap_err().kind(),io::ErrorKind::Unsupported'
    new=b'stdout(Stdio::from(io::stdout())).spawn().unwrap_err().kind(),io::ErrorKind::Unsupported'
    if raw.count(old)!=1:raise SystemExit("null assertion differs")
    derived=raw.replace(old,new)
    if name=="command_regression.rs":
        old=b'stdout(Stdio::from(fs::File::open(dir.join("child.txt")).unwrap())).spawn().unwrap_err().kind(),io::ErrorKind::Unsupported'
        new=b'stdout(Stdio::from(io::stderr())).spawn().unwrap_err().kind(),io::ErrorKind::Unsupported'
        if derived.count(old)!=1:raise SystemExit("file assertion differs")
        derived=derived.replace(old,new)
    dst=here/"src/bin"/name
    if dst.exists():
        if dst.read_bytes()!=derived:raise SystemExit(f"derived proof differs: {dst}")
    else:dst.write_bytes(derived)
    print(name,hashlib.sha256(derived).hexdigest())
