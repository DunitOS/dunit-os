#!/usr/bin/env python3
"""Generate a source overlay for pinned Rust std; never modify installed rust-src."""
import argparse
import hashlib
from pathlib import Path

FILES = {
    'alloc/mod.rs': ('706dfacf99825d71a20d601821f5db1edb115eb2eade3fb5f04709dcf093e549',
        'cfg_select! {\n', 'cfg_select! {\n    target_os = "dunit" => {\n        mod dunit;\n        use dunit as imp;\n    }\n'),
    'stdio/mod.rs': ('e3b9b913092c1a244febe60fd0410287c7b83a7eb83c7b28131364d23663e924',
        'cfg_select! {\n', 'cfg_select! {\n    target_os = "dunit" => {\n        mod dunit;\n        pub use dunit::*;\n    }\n'),
    'io/error/mod.rs': ('ebafe1b0913c7c1e45c71b0eda7b449a8ae0ef62ef4bb5b0d7a098078ee031d9',
        'cfg_select! {\n', 'cfg_select! {\n    target_os = "dunit" => {\n        mod dunit;\n        pub use dunit::*;\n    }\n'),
    'pal/mod.rs': ('57794188d2a62262f60007b23a6b33ae743f6e90287d2e0e60534c1671ac2614',
        'cfg_select! {\n', '#[cfg(target_os = "dunit")]\npub(crate) mod dunit_abi;\n\ncfg_select! {\n'),
}

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--rust-src', required=True, type=Path, help='root of pinned rust-src (contains library/)')
    p.add_argument('--output', required=True, type=Path, help='new directory, only contains overlay files')
    a = p.parse_args()
    suffix = Path('library/std/src/sys')
    native = Path(__file__).resolve().parent / 'upstream' / suffix
    base = a.rust_src / suffix
    if a.output.exists():
        p.error('output must be a new directory')
    staged = {}
    for name, (digest, old, new) in FILES.items():
        b = (base / name).read_bytes()
        if hashlib.sha256(b).hexdigest() != digest:
            p.error(f'pinned Rust source mismatch: {name}')
        s = b.decode('utf-8')
        if old not in s:
            p.error(f'selector missing: {name}')
        staged[name] = s.replace(old, new, 1).encode('utf-8')
    for name in ('alloc/dunit.rs', 'stdio/dunit.rs', 'io/error/dunit.rs', 'pal/dunit_abi.rs'):
        if (base / name).exists():
            p.error(f'unexpected preexisting upstream path: {name}')
        staged[name] = (native / name).read_bytes()
    for name, data in staged.items():
        out = a.output / suffix / name
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_bytes(data)
    print(f'{len(staged)} overlay files; allocator/raw I/O/errno selectors only; full std not yet supported')

if __name__ == '__main__':
    main()
