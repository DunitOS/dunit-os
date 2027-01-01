#!/usr/bin/env python3
"""Generate stage6 explicit Dunit TLS/sync/thread selectors from exact inputs."""
import argparse
import hashlib
from pathlib import Path

HERE=Path(__file__).resolve().parent
SYS=Path('library/std/src/sys')
ORIGINAL={
 'thread_local/mod.rs':'d121ea5be0a08434d06616499a32040a115a0596c2ab75ed10a888a35c9d3a5a',
 'sync/mutex/mod.rs':'a58c3f5605de2ec78f6b621fa1138042cc40088cf43e21694ab08129b47b1470',
 'sync/condvar/mod.rs':'4738e89e6ae37d1843dbf66e3ebbf51f74b375e8199af8965288aff3255f41ca',
 'sync/thread_parking/mod.rs':'b41e3911b3817ab6f666ab966077fd99258a59f823a77aa716c27516e136fbc9',
 'sync/once/mod.rs':'03fa76d79a5c65651bd627ffb2ec41f00afaccd9e0f81a48fa76201e192ce670',
 'sync/rwlock/mod.rs':'800959dcab669de71206b5492b81deb2765a183d323e2807daefee35fa00ae19',
 'thread/mod.rs':'2dc66998c5863bbaea5c2f07c0ba002f48a3f30a3f2febd5de621ed3a41cc679',
}
OUTPUT={
 'thread_local/mod.rs':'a8fcf92b75c6b126fd5b3f470d3f5266223fcf3bc64cb0cdcddfd16166ea9766',
 'sync/mutex/mod.rs':'e2e4842de25a4f803f515c5b0a5c7aa267af4b6c4138ca6f4342705687b29bae',
 'sync/condvar/mod.rs':'532fbef7ca6f8ee959142c6450c4fda18a94e159ddb6798de4e916551225197b',
 'sync/thread_parking/mod.rs':'80646be33ccfcd2759eeee8670621da48ea4abe0ee7bca85e9218c0cd856c6d1',
 'sync/once/mod.rs':'3d86879dd17214ace55480ceceb1a113a548e1ffb7c808be756ff8d88153e6fc',
 'sync/rwlock/mod.rs':'0721a61b7cb4de45bd5217cc250682eb642240e1c1513eb33031ad546b2058a0',
 'thread/mod.rs':'78b11d465aec310a2a5b4b18bbcfd3192017c3c73902304c6395d84cc9a967fb',
 'pal/dunit.rs':'27ded89cefab68770bf0e62f6521dfcdf43e39ebe2d8590723c57f4dc147e9bb',
 'pal/dunit_threads.rs':'703572a00c1dc262ae091a74ca874b26f6e38c6b1c28b2358e46337b6097d833',
 'pal/dunit_sync.rs':'513b5b10f3517f5c5bdbaeebb3790230901919f0725d21e9b3d25557f581df05',
 'thread/dunit.rs':'7e241c44fc2b68382f12733264bf3f1bb1e5d3516ae51a1aab40ad99a4177652',
}
def checked(path,digest):
    body=path.read_bytes()
    if hashlib.sha256(body).hexdigest()!=digest:raise ValueError(f'pinned source differs: {path}')
    return body

def replace(text,before,after):
    if text.count(before)!=1:raise ValueError('selector shape differs')
    return text.replace(before,after)

def main():
    p=argparse.ArgumentParser(description=__doc__)
    for arg in ('rust-src','stage3-overlay','stage4-overlay','stage5-overlay','output'):p.add_argument('--'+arg,type=Path,required=True)
    a=p.parse_args();a.output.mkdir(parents=True,exist_ok=False)
    checked(a.stage3_overlay/SYS/'pal/dunit.rs','13e188b45f9fc8e354a8e6cb13ddc319991fc2680bd0c32e2b6aeca0b80c306c')
    checked(a.stage4_overlay/SYS/'pal/dunit_threads.rs','e0ca169ba2ba469376cd5176dbbd6b92e9f00c748887bcdc0c9e83dddecc310c')
    checked(a.stage4_overlay/SYS/'thread/dunit.rs','f9db403cef183e71343e9264b50b53b578f023af2efe70ed3008c323eb218bb1')
    checked(a.stage5_overlay/SYS/'pal/mod.rs','5b993750472decedaa3e476331ab605dad7cec664defdc90e0d7adc340fdf434')
    selectors={name:checked(a.rust_src/SYS/name,pin).decode() for name,pin in ORIGINAL.items()}
    needle='pub(crate) mod key {\n    cfg_select! {\n'
    selectors['thread_local/mod.rs']=replace(selectors['thread_local/mod.rs'],needle,needle+'''        target_os = "dunit" => {
            mod racy;
            mod dunit;
            #[cfg(test)]
            mod tests;
            pub(super) use racy::LazyKey;
            #[cfg(any(not(target_thread_local), test))]
            pub(super) use dunit::get;
            pub(super) use dunit::{Key, set};
            use dunit::{create, destroy};
        }
''')
    for name in ('mutex','condvar','thread_parking'):
        k=f'sync/{name}/mod.rs';selectors[k]=replace(selectors[k],'any(target_family = "unix", target_os = "teeos")','any(target_family = "unix", target_os = "teeos", target_os = "dunit")')
    for name in ('once','rwlock'):
        k=f'sync/{name}/mod.rs';selectors[k]=replace(selectors[k],'        target_family = "unix",','        target_family = "unix",\n        target_os = "dunit",')
    selectors['thread/mod.rs']=replace(selectors['thread/mod.rs'],'cfg_select! {\n','''cfg_select! {
    target_os = "dunit" => {
        mod dunit;
        pub use dunit::{DEFAULT_MIN_STACK_SIZE, Thread, sleep, yield_now};
        #[expect(dead_code)]
        mod unsupported;
        pub use unsupported::{available_parallelism, current_os_id, set_name};
    }
''')
    files={name:body.encode() for name,body in selectors.items()}
    for name in ('pal/dunit.rs','pal/dunit_threads.rs','pal/dunit_sync.rs','thread/dunit.rs'):
        files[name]=checked(HERE/'upstream'/SYS/name,OUTPUT[name])
    for name,body in files.items():
        if hashlib.sha256(body).hexdigest()!=OUTPUT[name]:raise ValueError(f'reconstructed overlay differs: {name}')
        path=a.output/SYS/name;path.parent.mkdir(parents=True,exist_ok=True);path.write_bytes(body)
    print(f'{len(files)} exact stage6 overlay files; experimental restricted_std, no native rustc/Cargo claim')
if __name__=='__main__':main()
