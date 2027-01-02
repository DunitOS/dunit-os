#!/usr/bin/env python3
"""Derive strict old witnesses for the changed bare-name search contract only."""
from pathlib import Path
import hashlib
here = Path(__file__).resolve().parent
inputs = [
    ("rust_std_capture/src/main.rs", "0928a43dd30b3cf83f23be64d98df1b0dfb90b9d900e714bbeab68f487ceeb8d",
     '    assert_eq!(Command::new("rust_std_capture").stdout(Stdio::piped()).spawn().unwrap_err().kind(),io::ErrorKind::Unsupported);',
     '    assert_eq!(Command::new("rust_std_capture").env_clear().stdout(Stdio::piped()).spawn().unwrap_err().kind(),io::ErrorKind::NotFound);',
     "capture_regression.rs"),
    ("rust_std_capture/src/bin/command_regression.rs", "124369419941aaab8f4579a44e304dab9c485c408bfb94b18b447caa501ae0d5",
     '    assert_eq!(Command::new("rust_std_command").arg("never").spawn().unwrap_err().kind(),io::ErrorKind::Unsupported);',
     '    assert_eq!(Command::new("rust_std_command").env_clear().arg("never").spawn().unwrap_err().kind(),io::ErrorKind::NotFound);',
     "command_regression.rs"),
]
for source, digest, old, new, filename in inputs:
    data = (here.parent / source).read_bytes()
    if hashlib.sha256(data).hexdigest() != digest or data.count(old.encode()) != 1:
        raise SystemExit(f"previous proof differs: {source}")
    derived = data.replace(old.encode(), new.encode())
    dst = here / "src/bin" / filename
    if dst.exists():
        if dst.read_bytes() != derived:
            raise SystemExit(f"derived file differs: {dst}")
    else:
        dst.write_bytes(derived)
    print(filename, hashlib.sha256(derived).hexdigest())
