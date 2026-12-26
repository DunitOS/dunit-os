#!/usr/bin/env python3
"""Generate private exact-model QEMU 10 modern VirtIO net ownership evidence.

The external PCI_CFG inspection runs only with the disposable VM paused, after
confirmed retirement. It checks the known QEMU device identity, bus-master-off
command and capability headers before selecting any data window. It changes
only PCI_CFG selectors and queue_select, never a queue address or enable bit.
The fault lane injects only BME-off on the explicitly identified virtual NIC.
"""
import argparse
import json
from pathlib import Path


ROOT = Path(__file__).resolve().parent
BODY = "[NET:virtio] modern reset confirmed, BME off, both queue pointers clear; DMA retired"
QUEUE = "[NET] packet queue driver=virtio-net mode=poll"
LOST = "session failed, DMA retained"
BASE = 0x80001000  # explicit q35 00:02.0 fixture


def hmp(command, expected=None):
    a = {"execute": "human-monitor-command", "arguments": {"command-line":command}}
    if expected is not None:
        a["expect_return_contains"] = expected
    return a


def select(at, *, base=BASE):
    return hmp(f"o/w 0xcf8 0x{base|at:08x}")


def rd(at, width, value, *, base=BASE):
    fmt = {1:"b",2:"h",4:"w"}[width]
    return [select(at,base=base), hmp(f"i/{fmt} 0xcfc", f"0x{value:0{width*2}x}")]


def wr(at, width, value, *, base=BASE):
    fmt = {1:"b",2:"h",4:"w"}[width]
    return [select(at,base=base), hmp(f"o/{fmt} 0xcfc 0x{value:x}")]


def checked(at, width, value, *, base=BASE):
    return wr(at,width,value,base=base)+rd(at,width,value,base=base)


def cfg_target(offset, width, *, base=BASE):
    return checked(0x8c,4,offset,base=base)+checked(0x90,4,width,base=base)


def cfg_read(offset,width,value, *, base=BASE):
    return cfg_target(offset,width,base=base)+rd(0x94,width,value,base=base)


def cfg_write_read(offset,width,value, *, base=BASE):
    return cfg_target(offset,width,base=base)+checked(0x94,width,value,base=base)


def final_readback(command):
    # The QEMU 10.0.13 modern-only fixture's common cap is 0x40 (BAR4,
    # offset 0, extent 0x1000), PCI_CFG 0x84 and MSI-X 0x98. Verify exact
    # device/cap metadata and master-off before the first selector write.
    a = [{"execute":"stop"}] + rd(0,4,0x10411af4) + rd(4,2,command)
    a += rd(0x40,4,0x01100009) + rd(0x44,4,4) + rd(0x48,4,0) + rd(0x4c,4,0x1000)
    a += rd(0x84,4,0x05147009) + checked(0x88,1,4)
    a += cfg_read(20,1,0)  # real status remains reset
    for queue in (0,1):
        a += cfg_write_read(22,2,queue)
        a += cfg_read(28,2,0)
        for offset in range(32,56,4):
            a += cfg_read(offset,4,0)
    return a + [{"execute":"cont"}]


def wait(marker, n=1, timeout=60):
    return {"wait_marker":marker,"occurrences":n,"timeout":timeout,"poll_ms":5}


def item(marker, claim):
    return {"marker":marker,"claim":claim,"source":"kernel/src/drivers/net/virtio_net.rs"}


def manifest(mode):
    if mode != "fault":
        m=json.loads((ROOT/"net_virtio_modern_markers.json").read_text())
        m["run"]["actions"] += final_readback(0x0103 if mode=="bios" else 0x0003)
        return m
    a=[wait(QUEUE,timeout=45),{"execute":"stop"}]+rd(0,4,0x10411af4)+rd(4,2,0x0507)+checked(4,2,0x0503)+[{"execute":"cont"}]
    a += [wait(LOST,timeout=45),wait(BODY),wait("[INIT] netd: exited code=1 (failure)"),wait("[INIT] netd: restart (1/1)"),wait(QUEUE,2),wait(BODY,2,120),wait("[INIT] netd: restart budget exhausted",timeout=120)]
    a += final_readback(0x0103)
    return {"description":"Modern-only VirtIO NIC external BME loss, bounded native queue revocation, actual restart and independent final reset/queue pointer readback. Isolated hub, no network peer.",
            "run":{"ready_marker":"[INIT] start: PID 1 userspace service manager","actions":a},
            "required":[item("vendor=1af4 device=1041 kind=virtio-net","exact PCI function"),item(LOST,"native owner failure retains published DMA"),item(BODY,"verified reset and retirement"),item("[INIT] netd: exited code=1 (failure)","failed owner exits"),item("[INIT] netd: restart (1/1)","existing configured supervision"),item("[INIT] netd: restart budget exhausted","negative isolated peer lane completes")],
            "forbidden":["[PANIC]","[USER-FAULT]","[NET:virtio] modern DMA quarantined","[NETD-FIXTURE] native authority, faults, ARP, ICMP and UDP DNS passed"]}


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--mode",choices=("bios","uefi","fault"),required=True)
    p.add_argument("--output",type=Path,required=True)
    a=p.parse_args()
    with a.output.open("x") as f:
        json.dump(manifest(a.mode),f,indent=2)
        f.write("\n")


if __name__=="__main__":
    main()
