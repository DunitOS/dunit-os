#!/usr/bin/env python3
"""Experimental Dunit std: construct an isolated, pinned host-cross sysroot."""
import argparse, hashlib, json, shutil, shlex, subprocess
from pathlib import Path
HERE=Path(__file__).resolve().parent
def check(path,pin):
    body=path.read_bytes()
    if hashlib.sha256(body).hexdigest()!=pin: raise ValueError(f'input differs: {path}')
    return body
def replace(text,old,new):
    if text.count(old)!=1: raise ValueError(f'input shape differs: {old}')
    return text.replace(old,new)
p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--rust-toolchain',required=True,type=Path)
p.add_argument('--overlay',required=True,type=Path,action='append')
p.add_argument('--output',required=True,type=Path)
a=p.parse_args()
tool=a.rust_toolchain.resolve()
out=a.output.resolve()
version=subprocess.check_output([str(tool/'bin/rustc'),'-vV'],text=True)
if 'commit-hash: 6f5af70d544a37fcfaffeca6e18b7dd13ba9deaf' not in version or 'host: x86_64-unknown-linux-gnu' not in version: raise ValueError('wrong pinned rustc')
src=tool/'lib/rustlib/src/rust/library'
manifest=check(src/'Cargo.toml','b346ae33bd9648949894510a2bcc1d1f8b78c7301c3110e4a98b68bacd3b4584').decode()
lock=check(src/'Cargo.lock','90265c5e578b31a2d309d1ed63b39fc061f9eed874af0e12fbb9d88b6786128e').decode()
libc=src/'vendor/libc-0.2.191'
lib=check(libc/'src/lib.rs','929ad68438df6fe7fc2cf8bf1d1ccbef3e4a713717cc98947571bf166eacb521').decode()
dunit=check(HERE/'libc-dunit.rs','208650b5d96b85245cfdcc4066d39ceab56229c43515dedb460cdeb3af4380c0')
expected=json.loads((HERE/'overlay-inputs.json').read_text())
if len(a.overlay)!=len(expected): raise ValueError('supply six overlays in order')
for path,pins in zip(a.overlay,expected):
    files={x.relative_to(path).as_posix() for x in path.rglob('*') if x.is_file()}
    if files!=set(pins): raise ValueError(f'overlay file inventory differs: {path}')
    for name,pin in pins.items(): check(path/name,pin)
out.mkdir(parents=True,exist_ok=False)
dest=out/'sysroot/lib/rustlib/src/rust/library'
shutil.copytree(src,dest)
(out/'sysroot/lib/rustlib/x86_64-unknown-linux-gnu').symlink_to(tool/'lib/rustlib/x86_64-unknown-linux-gnu',target_is_directory=True)
for path,pins in zip(a.overlay,expected):
    for name in pins:
        if not name.startswith('library/'): raise ValueError('unexpected overlay prefix')
        file=dest.parent/name
        file.parent.mkdir(parents=True,exist_ok=True)
        shutil.copyfile(path/name,file)
patched=out/'libc-patched'
shutil.copytree(libc,patched)
lib=replace(lib,'mod macros;\nmod new;','mod macros;\n#[cfg(not(target_os = "dunit"))]\nmod new;')
lib=replace(lib,'pub use new::*;','#[cfg(not(target_os = "dunit"))]\npub use new::*;')
lib=replace(lib,'    } else if #[cfg(unix)] {','    } else if #[cfg(target_os = "dunit")] {\n        mod primitives;\n        pub use crate::primitives::*;\n        mod dunit;\n        pub use crate::dunit::*;\n    } else if #[cfg(unix)] {')
(patched/'src/lib.rs').write_text(lib)
(patched/'src/dunit.rs').write_bytes(dunit)
(dest/'Cargo.toml').write_text(replace(manifest,'[patch.crates-io]\n','[patch.crates-io]\nlibc = { path = '+json.dumps(str(patched))+' }\n'))
(dest/'Cargo.lock').write_text(replace(lock,'name = "libc"\nversion = "0.2.191"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\nchecksum = "65cd87c9a6d60536580b316ad985726104730a5151c99845f2490428ef91240a"\n','name = "libc"\nversion = "0.2.191"\n'))
linker=out/'link-native.py'
shutil.copyfile(HERE/'link-native.py',linker); linker.chmod(0o755)
target=json.loads((HERE/'x86_64-unknown-dunit.json').read_text())
target['linker']=str(linker)
(out/'x86_64-unknown-dunit.json').write_text(json.dumps(target,indent=2)+'\n')
wrapper=out/'rustc-wrapper.sh'
wrapper.write_text('#!/bin/sh\nexec '+shlex.quote(str(tool/'bin/rustc'))+' --sysroot '+shlex.quote(str(out/'sysroot'))+' "$@"\n')
wrapper.chmod(0o755)
print('private sysroot prepared:',out)
