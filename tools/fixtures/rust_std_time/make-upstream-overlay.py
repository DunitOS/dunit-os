#!/usr/bin/env python3
"""Generate stage-2 Rust std time overlay on top of pinned stage-1 PAL."""
import argparse
import hashlib
from pathlib import Path

def checked(path, expected):
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != expected:
        raise ValueError(f'pinned Rust source mismatch: {path}')
    return data.decode('utf-8')

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--rust-src', required=True, type=Path, help='original pinned rust-src (contains library/)')
    p.add_argument('--stage1-overlay', required=True, type=Path, help='stage-1 generated overlay')
    p.add_argument('--output', required=True, type=Path, help='new stage-2 overlay directory')
    a = p.parse_args()
    if a.output.exists(): p.error('output must be a new directory')
    suffix = Path('library/std/src/sys')
    base, prior = a.rust_src / suffix, a.stage1_overlay / suffix
    local = Path(__file__).resolve().parent / 'upstream' / suffix
    try:
        time = checked(base / 'time/mod.rs','f2e4541c0039f30207f44656c4b907fac66c7efc2354960e4f410bce25473807')
        pal = checked(prior / 'pal/mod.rs','c66375219f7ee7c7410683fdb36130777a19262d3de5d5e58fbbc89c3eeb0be8')
    except (OSError,ValueError) as e:
        p.error(str(e))
    files = {
        'time/mod.rs': time.replace('cfg_select! {\n','cfg_select! {\n    target_os = "dunit" => {\n        mod dunit;\n        use dunit as imp;\n    }\n',1).encode(),
        'pal/mod.rs': pal.replace('pub(crate) mod dunit_abi;\n','pub(crate) mod dunit_abi;\n#[cfg(target_os = "dunit")]\npub(crate) mod dunit_time;\n',1).encode(),
        'time/dunit.rs': (local / 'time/dunit.rs').read_bytes(),
        'pal/dunit_time.rs': (local / 'pal/dunit_time.rs').read_bytes(),
    }
    for name,data in files.items():
        destination=a.output / suffix / name
        destination.parent.mkdir(parents=True,exist_ok=True)
        destination.write_bytes(data)
    print('4 overlay files; Dunit std::time candidate, no full std or std::thread claim')

if __name__ == '__main__':
    main()
