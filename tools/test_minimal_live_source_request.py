#!/usr/bin/env python3
"""Actual Minimal DSH on-request acquisition using only the pinned local test CA.
No production root activation, no package build/install claim, no host devices.
"""
import argparse
import json
from pathlib import Path
from check_image_profile import check_iso, extract_iso, read_archive
from pack_pbc_network_fixture import make_fixture_iso
from pbc_network_fixture import generate_source, SOURCE_SIZE
from test_pbc_network import verify_wire
from test_minimal_live_pbc import READY, VOLATILE, FATAL, action, run

ROOT = Path(__file__).resolve().parents[1]
REQUEST = "[PBC-SOURCE] requesting sealed HTTPS fetcher"
ADMIT = "[INIT] pbc-fetcher: Live source requested"
SPAWN = "[INIT] pbc-fetcher: spawn pid="
FETCH = f"[PBC-FETCH] HTTPS verified {SOURCE_SIZE} bytes"
RESULT = "[INIT] pbc-fetcher: Live result recorded"
VERIFIED = f"pbc: verified source bzip2, {SOURCE_SIZE} bytes at /tmp/pbc-net-inbox/bzip2-source.tar.gz; not installed"
REFUSED = "pbc: Live source inbox not fresh"
AMBIGUOUS = "[INIT] ambiguous Live fetch policies"

def test(work, stock, archive, fetcher, accel):
    check_iso(stock,"minimal")
    entries=read_archive(extract_iso(stock,"/boot/root-archive.bin",work/"archive.bin"))
    kernel=work/"kernel.elf"
    extract_iso(stock,"/boot/kernel.elf",kernel)
    fixture=work/"tls"
    generate_source(archive,fixture)
    request_policy=(ROOT/"images/minimal/installed-network-v1/pbc-fetcher.toml").read_bytes()
    extras={
        "/system/libexec/pbc_fetcher":fetcher.read_bytes(),
        "/system/boot-services/pbc-fetch-on-request.policy":request_policy,
        "/system/boot-services/pbc-fetch.v1":(fixture/"pbc-fetch.v1").read_bytes(),
        "/system/boot-services/pbc-roots.dcrt":(fixture/"roots.dcrt").read_bytes(),
    }
    normal, ambiguous=work/"request.iso",work/"ambiguous.iso"
    make_fixture_iso(entries,extras,normal,kernel=kernel,console="live-terminal")
    make_fixture_iso(entries,{**extras,"/system/boot-services/pbc-fetcher.toml":request_policy},
                     ambiguous,kernel=kernel,console="live-terminal")
    actions=[{"wait_marker":"[NETD] DHCP bound 192.0.2.12","timeout":120},{"delay_ms":2500}]
    actions+=action("pbc --fetch-source bzip2",VERIFIED)
    actions+=action("pbc --fetch-source bzip2",REFUSED)
    actions+=action("exit","[INIT] live-terminal: stopped")
    data={"run":{"ready_marker":READY,"actions":actions,
                 "net_pbc_https":{"fixture":str(fixture),"mode":"source"}},
          "required":[READY,VOLATILE,REQUEST,ADMIT,SPAWN,FETCH,RESULT,VERIFIED,REFUSED,
                      "[INIT] live-terminal: stopped","[PROCESS-RUN] VFS handles clean"],
          "forbidden":FATAL+["[PBC-FETCH] refused","[PBC-LIVE]","gui_server: desktop ready"]}
    lane=work/"request"
    run(lane,normal,data,accel)
    verify_wire(lane,"source")
    serial=(lane/"qemu-serial.log").read_text(errors="replace")
    # PTY output may be mirrored twice, but kernel init's supervisor admission,
    # spawn and result are unique and must follow actual CLI request.
    assert serial.count(ADMIT)==serial.count(SPAWN)==serial.count(RESULT)==1
    assert serial.index(REQUEST)<serial.index(ADMIT)<serial.index(SPAWN)<serial.index(FETCH)<serial.index(RESULT)<serial.index(VERIFIED)
    denied={"run":{"ready_marker":READY,
                   "actions":action("init --live-terminal-v1","[INIT] live-terminal: scoped root unavailable")+
                             action("exit","[INIT] live-terminal: stopped")},
            "required":[READY,VOLATILE,AMBIGUOUS,"[INIT] live-terminal: scoped root unavailable",
                        "[INIT] live-terminal: stopped"],
            "forbidden":FATAL+["network grant delivered",SPAWN,FETCH,"[NETD] DHCP bound",ADMIT,RESULT]}
    run(work/"ambiguous",ambiguous,denied,accel)
    print("[MINIMAL-LIVE-PBC] native typed one-shot source acquisition and ambiguous-policy refusal PASS")

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("stock","archive","fetcher","workdir"):
        p.add_argument("--"+name,type=Path,required=True)
    p.add_argument("--accel",choices=("tcg","kvm"),default="tcg")
    args=p.parse_args()
    args.workdir.mkdir(parents=True,exist_ok=False)
    test(args.workdir.resolve(),args.stock.resolve(),args.archive.resolve(),args.fetcher.resolve(),args.accel)
