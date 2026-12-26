#!/usr/bin/env python3
"""Private native modern VirtIO RNG marker generation for QEMU 10.0.13.

External QMP checks only the exact disposable 00:05.0 function. Validates
PCI_CFG headers and every selector write before reading device data. No entropy
bytes are read through QMP or logged; queue address readback is a hardware
ownership witness, not a random quality test.
"""
import argparse
import json
from pathlib import Path
from prepare_modern_net_qmp_markers import rd, checked, select, cfg_target, cfg_read, cfg_write_read, hmp

BASE=0x80002800
READY="[VIRTIO-RNG] ready queue_size=1024 queue_bytes=28678 seeded=64B"
MODERN="[VIRTIO-RNG] modern PCI_CFG; VERSION_1; no optional features"
OFFLINE="[VIRTIO-RNG] device offline: completion timeout; DMA retired"
PARTIAL="[VIRTIO-RNG] unavailable initial_bytes=1B"


def marker(text):
    return {"marker":text,"claim":"actual native entropy driver/readiness or retirement result","source":"kernel/src/drivers/virtio_rng.rs"}


def rd_any(offset):
    # The exact data is captured instead of prescribing a physical address.
    return cfg_target(offset,4,base=BASE)+[select(0x94,base=BASE),hmp("i/w 0xcfc","portl[0x0cfc]")]


def manifest(mode):
    throttle=mode=="throttle-bios"
    command={"bios":0x0507,"uefi":0x0407,"throttle-bios":0x0103}[mode]
    actions=[{"execute":"stop"}]+rd(0,4,0x10441af4,base=BASE)+rd(4,2,command,base=BASE)
    actions+=rd(0x40,4,0x01100009,base=BASE)+rd(0x44,4,4,base=BASE)+rd(0x48,4,0,base=BASE)+rd(0x4c,4,0x1000,base=BASE)
    actions+=rd(0x84,4,0x05147009,base=BASE)+checked(0x88,1,4,base=BASE)
    actions+=cfg_read(20,1,0 if throttle else 15,base=BASE)+cfg_write_read(22,2,0,base=BASE)+cfg_read(28,2,0 if throttle else 1,base=BASE)
    if not throttle: actions+=cfg_read(24,2,1024,base=BASE)
    for offset in range(32,56,4):
        actions+=cfg_read(offset,4,0,base=BASE) if throttle else rd_any(offset)
    actions += [{"execute":"cont"}]
    required=[marker(MODERN),marker("[TERM-007] Starting main loop")]
    forbidden=["[PANIC]","[USER-FAULT]","[VIRTIO-RNG] init failed","DMA quarantined"]
    if throttle: required += [marker(OFFLINE),marker(PARTIAL)]; forbidden += ["[VIRTIO-RNG] ready"]
    else: required += [marker(READY)]; forbidden += ["[VIRTIO-RNG] unavailable","[VIRTIO-RNG] device offline"]
    return {"description":f"Private native modern-only VirtIO RNG {mode}; actual device and external queue ownership readback, not physical entropy quality", "run":{"ready_marker":"[TERM-007] Starting main loop","actions":actions},"required":required,"forbidden":forbidden}


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--mode",choices=("bios","uefi","throttle-bios"),required=True)
    p.add_argument("--output",type=Path,required=True)
    a=p.parse_args()
    with a.output.open("x") as f:
        json.dump(manifest(a.mode),f,indent=2);f.write("\n")


if __name__=="__main__": main()
