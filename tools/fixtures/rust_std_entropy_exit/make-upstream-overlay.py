#!/usr/bin/env python3
"""Stage trusted entropy, libc exit and Dunit constants after stage4."""
import argparse,hashlib
from pathlib import Path
PINS={'random/mod.rs':'a882a67d4bb4b31174366fce98e4072377d396b78d0e4f1e382464e9e78925b7','exit.rs':'f94d8624799ab116d2da48ca1393be1c1d58f1278a342fd95d93d42d60e1b836','env_consts.rs':'db1585c9edb839fd3fd48fd407d733483ba05f147a755bf0ec32aeb77356e8b7'}
PAL='078d9657a40300d602cc64364f7793816bae6afd3be30043d21378277faf44d1'
def checked(path,digest):
 b=path.read_bytes()
 if hashlib.sha256(b).hexdigest()!=digest:raise ValueError(f'pinned Rust source mismatch: {path}')
 return b
def replace_once(data,needle,new):
 if data.count(needle)!=1:raise ValueError(f'selector mismatch: {needle!r}')
 return data.replace(needle,new,1)
def main():
 p=argparse.ArgumentParser(description=__doc__)
 p.add_argument('--rust-src',required=True,type=Path);p.add_argument('--stage4-overlay',required=True,type=Path);p.add_argument('--output',required=True,type=Path)
 a=p.parse_args()
 if a.output.exists():p.error('output must be new')
 suffix=Path('library/std/src/sys');base=a.rust_src/suffix;prior=a.stage4_overlay/suffix;local=Path(__file__).resolve().parent/'upstream'/suffix
 try:
  files={name:checked(base/name,digest) for name,digest in PINS.items()}
  files['pal/mod.rs']=checked(prior/'pal/mod.rs',PAL)
  needle=b'cfg_select! {\n';files['random/mod.rs']=replace_once(files['random/mod.rs'],needle,needle+b'    target_os = "dunit" => {\n        mod dunit;\n        pub use dunit::fill_bytes;\n    }\n')
  needle=b'pub fn exit(code: i32) -> ! {\n    cfg_select! {\n';files['exit.rs']=replace_once(files['exit.rs'],needle,needle+b'        target_os = "dunit" => crate::sys::pal::dunit_exit::exit(code),\n')
  needle=b'#[cfg(target_os = "emscripten")]\npub mod os {\n';files['env_consts.rs']=replace_once(files['env_consts.rs'],needle,b'#[cfg(target_os = "dunit")]\npub mod os {\n    pub const FAMILY: &str = "";\n    pub const OS: &str = "dunit";\n    pub const DLL_PREFIX: &str = "lib";\n    pub const DLL_SUFFIX: &str = ".so";\n    pub const DLL_EXTENSION: &str = "so";\n    pub const EXE_SUFFIX: &str = "";\n    pub const EXE_EXTENSION: &str = "";\n}\n\n'+needle)
  needle=b'pub(crate) mod dunit_threads;\n';files['pal/mod.rs']=replace_once(files['pal/mod.rs'],needle,needle+b'#[cfg(target_os = "dunit")]\npub(crate) mod dunit_exit;\n')
  for name in ('random/dunit.rs','pal/dunit_exit.rs'):
   if (base/name).exists() or (prior/name).exists():raise ValueError(f'unexpected existing upstream path: {name}')
   files[name]=(local/name).read_bytes()
 except (OSError,ValueError) as e:p.error(str(e))
 for name,data in files.items():
  dest=a.output/suffix/name;dest.parent.mkdir(parents=True,exist_ok=True);dest.write_bytes(data)
 print('6 overlay files; trusted entropy/exit/constants, not full Rust std')
if __name__=='__main__':main()
