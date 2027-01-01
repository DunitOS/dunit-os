#!/usr/bin/env python3
"""Pack a test-only source witness; no compiled zlib package in the initrd."""
import argparse, hashlib, json, sys
from pathlib import Path
HERE=Path(__file__).resolve().parent
sys.path.insert(0,str(HERE.parents[1]))
from check_image_profile import read_archive,verify_entries
from pack_pbc_live_test import make_iso
from pack_pbc_source_live import check
from pack_protected_installer import read_regular

SDK_PIN="10cd7e3b53c34959f69727e8323ef6db16a2eb1a11c2389dbf637fe0733e5f4b"
INVENTORY_PIN="ecf43a1bd2b851c699dfdc82c022e0b0e992eb709a6a0bd781f717123b0c64b6"
TOOLS={
    "clang":("clang-v7",68510600,"92833b69842380f9c8dd0368ed230e67238c76e51b118949d246bd8bb7bdec20"),
    "ld.lld":("ld.lld-v6",41485960,"089254bc755cdceffda157952251a126abef01ea27b59bac41eaf69171ad8273"),
    "llvm-ar":("llvm-ar-v2",8273928,"a7100803612c2ea99b91477fbaf84059b525cbbab5a724a3d945738bcbabf06e"),
}
def main():
    p=argparse.ArgumentParser(description=__doc__)
    for x in ("stock","source","restore","sdk-inventory","builder","pbc","kernel","out"):
        p.add_argument("--"+x,type=Path,required=True)
    p.add_argument("--audit",type=Path)
    p.add_argument("--tamper-source",action="store_true")
    a=p.parse_args()
    stock=read_archive(read_regular(a.stock,32*1024*1024));verify_entries(stock,"minimal")
    extras={}
    rows=json.loads(check(HERE/"upstream-inventory.json",INVENTORY_PIN,128*1024))
    if len(rows)!=31:raise ValueError("source inventory")
    for row in rows:
        path=row["path"]
        data=check(a.source/path,row["sha256"],row["size"],True)
        blob=hashlib.sha1(b"blob "+str(len(data)).encode()+b"\x00"+data).hexdigest()
        if blob!=row["git_blob"]:raise ValueError("upstream Git blob identity")
        if path in ("configure","Makefile.in"):continue
        name="example.c" if path=="test/example.c" else path
        if "/" in name:raise ValueError("source leaf")
        extras["/zlib-src/"+name]=data
    if sum(k.startswith("/zlib-src/") for k in extras)!=29:raise ValueError("source subset")
    inventory=json.loads(check(a.sdk_inventory,SDK_PIN,128*1024))
    if len(inventory)!=560:raise ValueError("SDK inventory")
    strict=a.restore/"unpacked/sdk-sysroot-static"
    resource=a.restore/"unpacked/llvm/LLVM-23.1.5-Linux-X64/lib/clang/23/include"
    builtins=a.restore/"unpacked/packages/builtins/libclang_rt.builtins-x86_64.a"
    for row in inventory:
        dest=row["path"]
        if dest.startswith("/clang-res/include/"):file=resource/dest.removeprefix("/clang-res/include/")
        elif dest=="/clang-sdk/lib/libclang_rt.builtins-x86_64.a":file=builtins
        elif dest.startswith("/clang-sdk/"):file=strict/dest.removeprefix("/clang-sdk/")
        else:raise ValueError("SDK path")
        extras[dest]=check(file,row["sha256"],16*1024*1024)
    for name,(leaf,size,pin) in TOOLS.items():
        extras["/app/"+name]=check(a.restore/"clang-native-fixture"/leaf,pin,size,True)
    extras["/app/zlib-build-guest"]=check(a.builder,"d5f89a29669ebe29b01f2764f7785818e8b3141dc6ba0e1bbae55a08054aa8da",1024*1024)
    if a.audit is not None:
        if a.tamper_source:raise ValueError("audit must use exact source")
        extras["/app/pbc"]=check(a.pbc,"5973f9ea3ef5a782057a7367a55eac857b0a6b6b52e72c28ce960a2a9ec03648",8*1024*1024)
        extras["/app/zlib-native-audit"]=check(a.audit,"61882802a68df04c5069edcad6a9b97f9a2d3de4f199a8928812db4238bd875a",1024*1024)
        extras["/assets/zlib-review.json"]=check(HERE/"host-reference-review.json","82e6b7aaf6f4dfbf04dd0ee6529a9bdf4bfa22e4065cf8c18d527631680bead1",128*1024)
    else:
        extras["/app/pbc"]=check(a.pbc,"7eb1799081675e19eb11508c2c3d2737e3b0d927992d5476977667b8ba8adc01",8*1024*1024)
        prefix="/assets/pbc-live/"
        extras[prefix+"profile.v1"]=b"DUNIT-PBC-LIVE-V1\n"
        extras[prefix+"zlib-source-profile.v1"]=b"DUNIT-PBC-ZLIB-SOURCE-LIVE-V1\n"
        extras[prefix+"zlib-source-review.json"]=check(HERE/"source-review.json","9910e77f3e7788eb2fe4beb90262b3f039762217e1cf47d6eb8db69e421dc4aa",128*1024)
        extras[prefix+"sdk-inventory.json"]=check(a.sdk_inventory,SDK_PIN,128*1024)
        extras[prefix+"zlib-review.json"]=check(HERE/"review.json","a7cd265be4021cd8eaed90f96cc57889b10fd71fff5624efe8fdf86e1c675026",128*1024)
        if a.tamper_source:
            # Explicit negative test: one same-size mutated source byte after
            # exact pack-time verification; guest must refuse before build.
            path="/zlib-src/adler32.c";body=bytearray(extras[path]);body[len(body)//2]^=1;extras[path]=bytes(body)

    if any(x.endswith("/libz.a") or x.endswith(".o") and x.startswith("/zlib-src/") for x in stock|extras):
        raise ValueError("precompiled zlib forbidden")
    make_iso(stock,extras,a.out,a.kernel)
if __name__=="__main__":main()
