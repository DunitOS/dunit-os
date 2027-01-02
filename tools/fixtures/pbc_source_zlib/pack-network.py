#!/usr/bin/env python3
"""Sealed, isolated HTTPS zlib source image; no source or package payload."""
import argparse,sys
from pathlib import Path
HERE=Path(__file__).resolve().parent
sys.path.insert(0,str(HERE.parents[1]))
from check_image_profile import read_archive,verify_entries
from pack_protected_installer import read_regular
from pack_pbc_source_live import check
from pack_pbc_network_fixture import make_fixture_iso,ROOT
from pbc_network_fixture import ZLIB_SOURCE_POLICY
from compact_sdk_inputs import sdk_entries,SDK_PIN

BINARIES={
 "pbc":(283512,"af1e1cc1671a737d72066a3d88e46e32dffa842df1f0d1875ae4409f44d74531"),
 "pbc_fetcher":(285912,"af215719a57ea53aa1f486070402819cf3716720e058272cdd13d3bc506b1ffd"),
 "init":(122656,"e0fb0a87f4e3654f54ab1273d820b6d838950b61eaab73280452ad2dd4f510c3"),
 "pbc_live_network_witness":(54024,"d220a903263a140d3a4c6372bcf1831d64b657746d384541eca3b11625862be4"),
}
def build(stock,restore,sdk_inventory,builder,binaries,fixture,kernel,out,mode,desktop_archive=None):
    if mode not in ("good","corrupt","no-link","sdk-tamper"):raise ValueError("fixture mode")
    entries=read_archive(read_regular(stock,32*1024*1024));verify_entries(entries,"minimal")
    del entries["/app/pbc"]  # Keep the separately pinned worker / negative control isolated.
    if desktop_archive is not None:
        if mode!="good":raise ValueError("compact desktop proof is a good lane only")
        entries=read_archive(check(desktop_archive,"f4a470bd818239c63962a879a0e3bcceef9b3062337e0bd489a5570094e949cc",64*1024*1024))
        del entries["/app/init"]
        entries["/app/gui_server"]=check(ROOT/"build/userspace/gui_server","1971c2eb618b65b4600b51a397e18c05b8313dd2e48eb3b67441a4e7147e0c01",8*1024*1024)
        entries["/system/libexec/gui_welcome"]=check(ROOT/"build/userspace/gui_welcome","0575009d010ff77f1a2df169890189215d9b61e8a84b2f9b0d9bcb76b11ac322",8*1024*1024)
    extras={};context="/system/libexec/pbc-context";tools="/system/libexec/pbc-tools"
    for path,data in sdk_entries(restore,sdk_inventory).items():
        if path.startswith(("/clang-res/","/clang-sdk/")):dest=context+path
        elif path.startswith("/app/"):dest=tools+"/"+path.removeprefix("/app/")
        else:raise ValueError("unexpected context input")
        if dest in extras:raise ValueError("sealed overlap")
        extras[dest]=data
    extras.update({
        context+"/profile.v1":b"DUNIT-PBC-LIVE-V1\n",
        context+"/zlib-source-profile.v1":b"DUNIT-PBC-ZLIB-SOURCE-NET-LIVE-V1\n",
        context+"/sdk-inventory.json":check(sdk_inventory,SDK_PIN,128*1024),
        context+"/zlib-source-review.json":check(HERE/"source-review.json","9910e77f3e7788eb2fe4beb90262b3f039762217e1cf47d6eb8db69e421dc4aa",128*1024),
        context+"/zlib-review.json":check(HERE/"review.json","a7cd265be4021cd8eaed90f96cc57889b10fd71fff5624efe8fdf86e1c675026",128*1024),
        tools+"/zlib-build-guest":check(builder,"396b68d68393db2c000c9846c26a2560d2b808554ab5625a9786273929d37580",60728,True),
        "/system/libexec/netd":check(ROOT/"build/userspace/netd","289119b43553c13d1a20f2cf63f0e457e445ae6d2282159c4fcfd6d8f2cf1586",380760,True),
        "/system/boot-services/netd.toml":(ROOT/"services/boot/netd.toml").read_bytes(),
        "/system/boot-services/pbc-fetch-on-request.policy":(ROOT/"images/minimal/installed-network-v1/pbc-fetcher.toml").read_bytes(),
        "/system/boot-services/pbc-fetch.v1":read_regular(fixture/"pbc-fetch.v1",1024),
        "/system/boot-services/pbc-roots.dcrt":read_regular(fixture/"roots.dcrt",16*1024),
        "/system/share/network/defaults.toml":(ROOT/"assets/network/defaults.toml").read_bytes(),
        "/system/services/pbc-proof.toml":b'name = "pbc-proof"\nexec = "/app/pbc_live_network_witness"\nunprivileged = true\nrestart = "never"\ncritical = false\nmax_restarts = 0\n',
    })
    for name,(size,pin) in BINARIES.items():
        dest={"pbc":tools+"/pbc","pbc_fetcher":"/system/libexec/pbc_fetcher",
              "init":"/app/init","pbc_live_network_witness":"/app/pbc_live_network_witness"}[name]
        extras[dest]=check(binaries/name,pin,size,True)
    if extras["/system/boot-services/pbc-fetch.v1"]!=ZLIB_SOURCE_POLICY:raise ValueError("wrong zlib HTTPS policy")
    expected=b'name = "pbc-fetcher"\nexec = "/system/libexec/pbc_fetcher"\nnet_connect = 2\nrestart = "never"\ncritical = false\nmax_restarts = 0\n'
    if extras["/system/boot-services/pbc-fetch-on-request.policy"]!=expected:raise ValueError("scope2 policy differs")
    if mode in ("corrupt","no-link"):extras["/assets/pbc-live/expect-request-failure.v1"]=b"REFUSE-REQUEST\n"
    if mode=="sdk-tamper":
        path=context+"/clang-sdk/include/stdio.h";data=bytearray(extras[path]);data[len(data)//2]^=1;extras[path]=bytes(data)
        extras["/assets/pbc-live/expect-zlib-context-failure.v1"]=b"REFUSE-CONTEXT\n"
    if any(p.startswith(("/tmp/","/zlib-src/","/bzip2-src/")) or p.endswith(("/libz.a","/zlib-source.tar.gz","/pbc-fetcher.toml"))
           for p in entries.keys()|extras.keys()):raise ValueError("unexpected embedded source/build/boot fetcher")
    make_fixture_iso(entries,extras,out,volatile=True,kernel=kernel)

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("stock","restore","sdk-inventory","builder","binaries","fixture","kernel","out"):
        p.add_argument("--"+name,type=Path,required=True)
    p.add_argument("--mode",choices=("good","corrupt","no-link","sdk-tamper"),default="good")
    p.add_argument("--desktop-archive",type=Path)
    a=p.parse_args();build(a.stock,a.restore,a.sdk_inventory,a.builder,a.binaries,a.fixture,a.kernel,a.out,a.mode,a.desktop_archive)
