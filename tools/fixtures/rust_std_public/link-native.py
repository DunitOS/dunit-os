#!/usr/bin/env python3
"""Static SDK linker for the experimental host-cross Rust std witness."""
from pathlib import Path
import hashlib,json,os,sys,subprocess
def pin(p,expected):
    if hashlib.sha256(p.read_bytes()).hexdigest()!=expected: raise SystemExit(f'SDK input differs: {p}')
    return str(p)
sdk=Path(os.environ['DUNIT_SYSROOT']).resolve()
ld=Path(os.environ['DUNIT_LLVM_BIN']).resolve()/'ld.lld'
builtins=Path(os.environ['DUNIT_BUILTINS']).resolve()
unwind=Path(os.environ['DUNIT_LIBUNWIND']).resolve()
log=Path(os.environ['DUNIT_LINK_LOG']).resolve()
args=sys.argv[1:]
if args[:2]==['-flavor','gnu']:args=args[2:]
for x in args:
    if 'gcc_s' in x or x in ('-lgcc','-lgcc_eh','-lgcc_s') or '/rustlib/x86_64-unknown-linux-gnu/lib/' in x:
        raise SystemExit(f'host runtime argument refused: {x}')
command=[pin(ld,'6f4b80ec87e2f2aca80a90564b0cbff2e223ba95cba1c8a40f288ae4e74f6337'),'-m','elf_x86_64','-static','--no-dynamic-linker','--no-undefined','-z','separate-loadable-segments','-z','noexecstack','-z','relro','-z','now',f'--sysroot={sdk}',f'-L{sdk}/lib',f'-L{unwind.parent}',
pin(sdk/'lib/crt1.o','0bf7d10e84d9503a9790717c993f6b0a3da8e664c4b95afe1ac8b1c80288f9a1'),
pin(sdk/'lib/crti.o','00741e79ec4076ba78d36f47ad34875a22d744bd587dcdf2dc40ecd898211826'),*args,'--start-group',
pin(sdk/'lib/libc.a','4c018503f82c25b84898206260c2347ff4b5e54f61a284d550953e2e30b3a138'),
pin(builtins,'510e2761d5daef95e1471638cc59062e848461755715c26cb8be0c2113fb8030'),
pin(unwind,'22522e0defadcef10f2e4a506747e56e08fa8a8d4b2944dc03b13b7da534a6bf'),'--end-group',
pin(sdk/'lib/crtn.o','8ed7acba3a8365b6a7290bf6d3e220185c538961dbb1118e170d7699789d832d')]
output=Path(args[args.index('-o')+1]).name if '-o' in args else 'unknown'
log.mkdir(parents=True,exist_ok=True)
(log/('link-'+output+'.json')).write_text(json.dumps(command,indent=2)+'\n')
raise SystemExit(subprocess.run(command).returncode)
