#!/usr/bin/env python3
"""Stage raw pthread PAL and unselected std adapters on top of stage3."""
import argparse,hashlib
from pathlib import Path
p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--rust-src',required=True,type=Path)
p.add_argument('--stage3-overlay',required=True,type=Path)
p.add_argument('--output',required=True,type=Path)
a=p.parse_args()
if a.output.exists():p.error('output must be new')
suffix=Path('library/std/src/sys')
base=a.rust_src/suffix
prior=a.stage3_overlay/suffix
local=Path(__file__).resolve().parent/'upstream'/suffix
pal=(prior/'pal/mod.rs').read_bytes()
if hashlib.sha256(pal).hexdigest()!='3062028e9fb808f7e2a04e90011cff345ae675b6220cb6347926e06f3326da9d':
 p.error('stage3 PAL selector mismatch')
needle=b'pub(crate) mod dunit_startup;\n'
assert pal.count(needle)==1
files={'pal/mod.rs':pal.replace(needle,needle+b'#[cfg(target_os = "dunit")]\n#[allow(dead_code)]\npub(crate) mod dunit_threads;\n')}
for name in ('pal/dunit_threads.rs','thread/dunit.rs','thread_local/key/dunit.rs'):
 if (base/name).exists():p.error(f'unexpected upstream path: {name}')
 files[name]=(local/name).read_bytes()
for name,data in files.items():
 out=a.output/suffix/name;out.parent.mkdir(parents=True,exist_ok=True);out.write_bytes(data)
print('4 overlay files; raw pthread PAL and unselected candidate std adapters')
