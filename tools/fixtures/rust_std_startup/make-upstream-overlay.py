#!/usr/bin/env python3
"""Generate stage-3 Dunit std startup/args overlay after stage-2 time PAL."""
import argparse
import hashlib
from pathlib import Path

def checked(path, expected):
    data=path.read_bytes()
    if hashlib.sha256(data).hexdigest()!=expected:
        raise ValueError(f'pinned Rust source mismatch: {path}')
    return data.decode('utf-8')

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--rust-src',required=True,type=Path,help='original pinned rust-src (contains library/)')
    p.add_argument('--stage2-overlay',required=True,type=Path,help='stage-2 generated overlay')
    p.add_argument('--output',required=True,type=Path,help='new stage-3 overlay directory')
    a=p.parse_args()
    if a.output.exists(): p.error('output must be a new directory')
    suffix=Path('library/std/src/sys')
    base,prior=a.rust_src/suffix,a.stage2_overlay/suffix
    local=Path(__file__).resolve().parent/'upstream'/suffix
    try:
        args=checked(base/'args/mod.rs','412b94c48bf9f1578e1e688a86bb3ec9d634e6ea714f1d36358ef22459f1959d')
        pal=checked(prior/'pal/mod.rs','2762c5bdad6258bc5d7ccb1a7d13e7174a4c52b7ce6c81d7bbe53bbfdd4bd539')
    except (OSError,ValueError) as e:
        p.error(str(e))
    args=args.replace('    target_family = "windows",\n','    target_family = "windows",\n    target_os = "dunit",\n',1)
    args=args.replace('cfg_select! {\n','cfg_select! {\n    target_os = "dunit" => {\n        mod dunit;\n        pub use dunit::*;\n    }\n',1)
    pal=pal.replace('pub(crate) mod dunit_time;\n','pub(crate) mod dunit_time;\n#[cfg(target_os = "dunit")]\npub(crate) mod dunit_startup;\n',1)
    pal=pal.replace('cfg_select! {\n','cfg_select! {\n    target_os = "dunit" => {\n        mod dunit;\n        pub use self::dunit::*;\n    }\n',1)
    files={'args/mod.rs':args.encode(),'pal/mod.rs':pal.encode()}
    for name in ('args/dunit.rs','pal/dunit.rs','pal/dunit_startup.rs'):
        if (base/name).exists(): p.error(f'unexpected preexisting upstream path: {name}')
        files[name]=(local/name).read_bytes()
    for name,data in files.items():
        out=a.output/suffix/name
        out.parent.mkdir(parents=True,exist_ok=True)
        out.write_bytes(data)
    print('5 overlay files; Dunit startup/args candidate; no full std or std::env selector')

if __name__=='__main__': main()
