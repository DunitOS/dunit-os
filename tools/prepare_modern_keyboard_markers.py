#!/usr/bin/env python3
"""Private x86 VirtIO keyboard acceptance on exact QEMU q35 00:05.0.

The VM has i8042 disabled; no USB keyboard. Independent PCI_CFG readback
checks known capability fields before selecting each window; the negative
lane only removes bus mastering from the identified disposable device.
"""
import argparse
import json
from pathlib import Path
from prepare_modern_net_qmp_markers import rd, checked, select, cfg_target, cfg_read, cfg_write_read, hmp

BASE=0x80002800
READY="[VIRTIO-KBD] ready PCI_CFG VERSION_1 eventq=1024 statusq=1024 buffers=8192B"
TERMINAL="[TERM-007] Starting main loop"
OFFLINE="[VIRTIO-KBD] offline: PCI ownership lost; DMA retired; released_keys=1"
REFUSED="[VIRTIO-KBD] not keyboard; no DMA published"


def item(text):
    return {"marker":text,"claim":"actual keyboard owner or native terminal behavior","source":"kernel/src/drivers/virtio_keyboard.rs"}


def wait(text,n=1,timeout=25):
    return {"wait_marker":text,"occurrences":n,"timeout":timeout}


def key(code,down):
    return {"execute":"input-send-event","arguments":{"events":[{"type":"key","data":{"down":down,"key":{"type":"qcode","data":code}}}]}}


def rd_any(offset):
    return cfg_target(offset,4,base=BASE)+[select(0x94,base=BASE),hmp("i/w 0xcfc","portl[0x0cfc]")]


def readback(command,reset):
    a=[{"execute":"stop"}]+rd(0,4,0x10521af4,base=BASE)+rd(4,2,command,base=BASE)
    a+=rd(0x40,4,0x01100009,base=BASE)+rd(0x44,4,4,base=BASE)+rd(0x48,4,0,base=BASE)+rd(0x4c,4,0x1000,base=BASE)
    a+=rd(0x84,4,0x05147009,base=BASE)+checked(0x88,1,4,base=BASE)
    a+=cfg_read(20,1,0 if reset else 15,base=BASE)
    for i in (0,1):
        a+=cfg_write_read(22,2,i,base=BASE)+cfg_read(28,2,0 if reset else 1,base=BASE)+cfg_read(24,2,1024,base=BASE)
        for offset in range(32,56,4):
            a+=cfg_read(offset,4,0,base=BASE) if reset else rd_any(offset)
    return a+[{"execute":"cont"}]


def manifest(mode):
    forbidden=["[PANIC]","[USER-FAULT]","[VIRTIO-KBD] init failed","DMA quarantined"]
    required=[item(TERMINAL)]
    if mode=="mouse":
        required.append(item(REFUSED)); forbidden.append(READY)
        actions=readback(0x0103,True)
    else:
        actions=readback(0x0407 if mode=="uefi" else 0x0507,False)
        required += [item(READY),item("MiXeD+42"),item("lower_case")]
        actions += [{"type_text":"echo MiXeD+42x","submit":False,"key_interval_ms":100},
                    {"execute":"send-key","arguments":{"keys":[{"type":"qcode","data":"backspace"}],"hold-time":40}},
                    {"delay_ms":120},{"type_text":""},wait("MiXeD+42"),
                    {"type_text":"x","submit":False},
                    {"execute":"send-key","arguments":{"keys":[{"type":"qcode","data":"up"}],"hold-time":40}},
                    {"delay_ms":120},{"type_text":""},wait("MiXeD+42",3),
                    {"type_text":"echo lower_case","key_interval_ms":100},wait("lower_case")]
        if mode=="fault":
            actions += [key("shift",True),{"delay_ms":500},{"execute":"stop"}]+rd(0,4,0x10521af4,base=BASE)+rd(4,2,0x0507,base=BASE)+checked(4,2,0x0503,base=BASE)+[{"execute":"cont"},wait(OFFLINE)]
            actions += readback(0x0103,True)
            actions += [key("shift",False),{"type_text":"echo should_not_execute","key_interval_ms":100},{"delay_ms":1000}]
            required += [item(OFFLINE)]; forbidden += ["should_not_execute"]
        else:
            forbidden += ["[VIRTIO-KBD] offline"]
    return {"description":f"Private native modern VirtIO {mode} keyboard/ownership qualification", "run":{"ready_marker":TERMINAL,"actions":actions},"required":required,"forbidden":forbidden}


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--mode",choices=("bios","uefi","fault","mouse"),required=True)
    p.add_argument("--output",type=Path,required=True)
    a=p.parse_args()
    with a.output.open("x") as f:
        json.dump(manifest(a.mode),f,indent=2);f.write("\n")


if __name__=="__main__": main()
