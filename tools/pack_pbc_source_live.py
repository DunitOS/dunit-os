#!/usr/bin/env python3
"""Exact source-only native bzip2 qualification capsule; no binary fallback."""
import argparse
import hashlib
import json
from pathlib import Path
from check_image_profile import read_archive,verify_entries
from installed_system import _read_managed_pbc
from pack_protected_installer import read_regular
from pack_pbc_live_test import ROOT, PIN, make_iso

SOURCE_PIN='a73fd10f4c5fdc5631d100c3555be80c494ef89b4c4cceaa651d8bcb1211fbe0'
SDK_PIN='12955f582754713ff9558d39892664b841eb07593ae1a469f5e8f4fc2e31d650'
ABI_PIN='cc71f26bb443a90817cb52179c141ed136e5bbd4bcfddc232d8bf54894c1bf01'
WITNESS_PIN='52862e28b9a977a296462a2a89c2ead9c6ebbb64eac7e79555bdfb4278da5dd8'
TOOLS={
 '/app/clang':('clang-v7',68510600,'92833b69842380f9c8dd0368ed230e67238c76e51b118949d246bd8bb7bdec20'),
 '/app/ld.lld':('ld.lld-v6',41485960,'089254bc755cdceffda157952251a126abef01ea27b59bac41eaf69171ad8273'),
 '/app/llvm-ar':('llvm-ar-v2',8273928,'a7100803612c2ea99b91477fbaf84059b525cbbab5a724a3d945738bcbabf06e'),
 '/app/bzip2-build-guest':('bzip2-build-guest',53488,'6bdf20f40b9267b484a214a3496f2b06620bf64a5f84c4035f01cbc0cc43101d'),
}
PREFIX='/assets/pbc-live/'

def check(path,sha,limit,exact=False):
    if not exact and sha==hashlib.sha256(b"").hexdigest():
        if path.is_symlink() or not path.is_file() or path.stat().st_size!=0:raise RuntimeError("empty SDK leaf differs")
        return b""
    data=read_regular(path,limit,exact=exact)
    if hashlib.sha256(data).hexdigest()!=sha:raise RuntimeError('pinned source context differs: '+str(path))
    return data

def source_entries(stock,capsule,review,restore,builder,network=False):
    entries=read_archive(read_regular(stock,32*1024*1024));verify_entries(entries,'minimal')
    del entries["/app/pbc"]  # Replace the verified stock discovery client only in this test image.
    src=check(capsule/'source-review.json',SOURCE_PIN,128*1024)
    body=json.loads(src);rows=body['files'];assert len(rows)==11
    extras={PREFIX+'profile.v1':b'DUNIT-PBC-LIVE-V1\n',PREFIX+'source-profile.v1':b'DUNIT-PBC-SOURCE-LIVE-V1\n',
        PREFIX+'source-review.json':src,PREFIX+'review.json':check(review,PIN,128*1024)}
    if {p.name for p in (capsule/'source').iterdir()}!={r['path'] for r in rows}:raise RuntimeError('source capsule inventory differs')
    for r in rows:
        verified=check(capsule/'source'/r['path'],r['sha256'],r['size'],True)
        if not network:extras['/bzip2-src/'+r['path']]=verified
    witness=check(capsule/'native_witness.c',WITNESS_PIN,8306,True)
    if network:
        extras[PREFIX+'source-origin.v1']=b'DUNIT-PBC-NET-SOURCE-V1\n'
        extras[PREFIX+'native_witness.c']=witness
    else:extras['/bzip2-src/native_witness.c']=witness
    abi=check(capsule/'abi-inventory.json',ABI_PIN,128*1024)
    for e in json.loads(abi):check(ROOT/'abi'/e['path'],e['sha256'],1024*1024)
    inventory=sorted(json.loads(read_regular(capsule/'sdk-inventory.json',512*1024)),key=lambda e:e['path'])
    canonical=(json.dumps(inventory,sort_keys=True,separators=(',',':'))+'\n').encode()
    if len(inventory)!=2252 or hashlib.sha256(canonical).hexdigest()!=SDK_PIN:raise RuntimeError('SDK inventory identity differs')
    extras[PREFIX+'sdk-inventory.json']=canonical
    strict=restore/'unpacked/sdk-sysroot-static';localized=restore/'localized-runtime/libcxx';packages=restore/'unpacked/packages';resource=restore/'unpacked/llvm/LLVM-23.1.5-Linux-X64/lib/clang/23/include'
    for e in inventory:
        path=e['path'];relative=path.removeprefix('/clang-sdk/')
        if path.startswith('/clang-res/include/'):file=resource/path.removeprefix('/clang-res/include/')
        elif path.startswith('/clang-sdk/include/c++/v1/'):file=localized/relative
        elif path.startswith('/clang-sdk/include/'):file=strict/relative
        elif path=='/clang-sdk/lib/libclang_rt.builtins-x86_64.a':file=packages/'builtins/libclang_rt.builtins-x86_64.a'
        elif path=='/clang-sdk/lib/libc++.a':file=localized/'lib/libc++.a'
        elif path=='/clang-sdk/lib/libc++abi.a':file=packages/'libcxxabi/lib/libc++abi.a'
        elif path=='/clang-sdk/lib/libunwind.a':file=packages/'libunwind/lib/libunwind.a'
        elif path.startswith('/clang-sdk/lib/'):file=strict/relative
        else:raise RuntimeError('SDK path outside exact toolchain')
        extras[path]=check(file,e['sha256'],16*1024*1024)
    for dest,(name,size,sha) in TOOLS.items():
        path=builder if dest=='/app/bzip2-build-guest' else restore/'clang-native-fixture'/name
        extras[dest]=check(path,sha,size,True)
    extras['/app/pbc']=_read_managed_pbc(ROOT,8*1024*1024)
    if any(p=='/app/bzip2' or p.endswith('/libbz2.a') or 'reviewed-stage' in p for p in entries|extras):raise RuntimeError('source image must not embed built package')
    if network and any(p.startswith("/bzip2-src/") for p in entries|extras):raise RuntimeError("network source must be fetched, not embedded")
    return entries,extras

def build(stock,capsule,review,restore,builder,out):
    entries,extras=source_entries(stock,capsule,review,restore,builder)
    make_iso(entries,extras,out)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for arg in ('stock','capsule','review','restore','builder','out'):p.add_argument('--'+arg,type=Path,required=True)
    a=p.parse_args();build(a.stock,a.capsule,a.review,a.restore,a.builder,a.out)
