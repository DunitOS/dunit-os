#!/usr/bin/env python3
"""Actual protected installed-session acceptance on fresh regular virtual NVMe images."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import struct
import tempfile
import zlib

from fixtures.preserve_install import make_fixture, check_fixture
from fixtures.preserve_install.check_fixture import load_gpt, read, digest
from pack_protected_installer import (ESP_BYTES,SYSTEM_BYTES,SEED_BYTES,SYSTEM_NAME,SEED_NAME,
    MANIFEST_NAME,read_archive,make_manifest,image_hash,read_regular,make_live_iso,MIB)
from pack_initrd import pack
from test_preserve_install import run_case,markers
B=512
ROOT=Path(__file__).resolve().parents[1]
GUIDS=(bytes.fromhex("28732ac11ff8d211ba4b00a0c93ec93b"),b"DUNIT\0SYSTEM\0\0\0\x01",b"DUNIT\0DATA\0\0\0\0\0\x02")
VERIFIED="[INSTALL-PROTECTED] full ESP, System and Data verified"
COMMITTED="[INSTALL-PROTECTED] both GPT copies committed; no live mount or grant"
SUCCESS="Dunit OS protected session installed successfully"
PREVIEW="This preview made no writes."
INIT="pbc init"
DENY="touch /var/pbc/denied"
FSCK="exec /system/bin/fsck_dunit"
PROOF="echo native-protected-boot > /var/proof"
CAT="cat /var/proof"
BASE="[INIT] installed-system-v1: managed terminal spawned pid="


def expect_disk(work,mode,bundle,initial):
    disk=work/(mode+".img")
    entries=read_archive(read_regular(bundle/"root-archive.bin",65*MIB))
    images=(image_hash(bundle/"installer-esp.img",ESP_BYTES).hex(),hashlib.sha256(entries[SYSTEM_NAME]).hexdigest())
    seed=entries[SEED_NAME]
    assert len(seed)==SEED_BYTES
    blocks=disk.stat().st_size//B
    with disk.open("rb") as f:
        hp,ap=load_gpt(f,"primary",blocks);hb,ab=load_gpt(f,"backup",blocks)
        assert ap==ab and hp[56:72]==hb[56:72]
        slots={i:ap[(i-1)*128:i*128] for i in range(1,129)}
        if mode=="whole":
            ids=(1,2,3);start,end=2048,blocks-33
            assert read(f,0,1)[510:512]==b"\x55\xaa"
            assert all(not any(v) for i,v in slots.items() if i not in ids)
        else:
            ids=(2,7,3) if mode=="selected" else (2,3,5)
            meta=json.loads((work/(mode+"-before.json")).read_text())
            assert hp[56:72]==bytes.fromhex(meta["disk_guid"])
            assert hashlib.sha256(read(f,0,1)).hexdigest()==meta["mbr_sha256"]
            original={int(i):bytes.fromhex(v) for i,v in meta["original_entries"].items()}
            assert all(v==original.get(i,bytes(128)) for i,v in slots.items() if i not in ids)
            start,end=meta["target_first_lba"],meta["target_last_lba"]+1
            ranges=[(34,start-34),(end,blocks-33-end)]
            assert [digest(f,lba,n) for lba,n in ranges]==meta["outside_hashes"]
        parts=[slots[i] for i in ids]
        assert tuple(p[:16] for p in parts)==GUIDS
        assert len({p[16:32] for p in parts})==3 and all(any(p[16:32]) for p in parts)
        if mode!="whole": assert all(p[16:32] not in {v[16:32] for v in original.values()} for p in parts)
        spans=[struct.unpack_from("<QQ",p,32) for p in parts]
        e,s,d=spans
        assert e==(start,start+ESP_BYTES//B-1)
        assert s==(e[1]+1,e[1]+SYSTEM_BYTES//B)
        assert d==(s[1]+1,end-1)
        assert tuple(digest(f,lba,hi-lba+1) for lba,hi in spans[:2])==images
        h=read(f,d[0],1); assert h==read(f,d[0]+1,1) and h[:8]==b"DUNITFS3"
        assert zlib.crc32(h[:508])==struct.unpack_from("<I",h,508)[0]
        total,generation=struct.unpack_from("<QQ",h,16)
        active,nodes,record,bitmap,slot=struct.unpack_from("<IIIII",h,32)
        a,b,first_data=struct.unpack_from("<QQQ",h,64)
        assert total==d[1]-d[0]+1 and nodes==1024 and record==256
        assert bitmap==(total+4095)//4096 and slot==bitmap+512 and (a,b,first_data)==(2,2+slot,2+2*slot)
        assert active in (0,1)
        current=read(f,d[0]+(a if active==0 else b),slot)
        assert zlib.crc32(current)==struct.unpack_from("<I",h,88)[0]
        if initial:
            assert generation==1 and active==0 and current[bitmap*B:]==seed
            bits=int.from_bytes(current[:bitmap*B],"little")
            assert bits==(1<<first_data)-1
            assert not any(read(f,d[0]+b,slot))
        else:
            assert generation>1
        print(mode,"initial" if initial else "reopen",": exact ESP/System, mirrored Data generation",generation,"blocks",total,"GPT/neighbor fences verified",flush=True)


def manifest(commands,waits,required,forbidden):
    m=markers(commands,waits,required,forbidden)
    for actions in m["run"]["command_actions"].values():
        for action in actions:
            if action.get("wait_marker")==VERIFIED:action["timeout"]=420
    return m


def test_missing_or_corrupt_assets(work,bundle,accel):
    entries=read_archive(read_regular(bundle/"root-archive.bin",65*MIB))
    for mode in ("missing","corrupt"):
        bad=work/("bad-"+mode);bad.mkdir()
        os.link(bundle/"installer-esp.img",bad/"installer-esp.img")
        altered=dict(entries)
        if mode=="missing":
            for key in (SYSTEM_NAME,SEED_NAME,MANIFEST_NAME):del altered[key]
        else:
            raw=bytearray(altered[MANIFEST_NAME]);raw[48]^=0x80
            altered[MANIFEST_NAME]=bytes(raw)
        (bad/"root-archive.bin").write_bytes(pack(sorted(altered.items())))
        iso=make_live_iso(ROOT,bad)
        disk=work/(mode+".img")
        with disk.open("xb") as f:f.truncate(512*MIB)
        before=hashlib.file_digest(disk.open("rb"),"sha256").hexdigest()
        plan="install.dunit nvme0n1 --plan-whole"
        legacy="install.dunit nvme0n1 --yes"
        error="installer payload is invalid"
        commands=[plan,legacy]
        run_case(work,iso,mode,mode+"-reject",manifest(commands,{c:[error] for c in commands},[error],[PREVIEW,VERIFIED,COMMITTED,SUCCESS]),accel)
        assert hashlib.file_digest(disk.open("rb"),"sha256").hexdigest()==before
        print(mode,": invalid payload refused; complete disk unchanged",flush=True)


def test(work,iso,bundle,accel,modes):
    # Both files are ordinary private artifacts, never a physical device.
    raw=read_archive(read_regular(bundle/"root-archive.bin",65*MIB))
    assert raw[MANIFEST_NAME]==make_manifest(image_hash(bundle/"installer-esp.img",ESP_BYTES),raw[SYSTEM_NAME],raw[SEED_NAME])
    make_fixture.ROOT=work;check_fixture.ROOT=work
    if "free" in modes or "selected" in modes:
        templates={i:make_fixture.template(i) for i in make_fixture.SLOTS}
    for mode in modes:
        if mode=="whole":
            with (work/"whole.img").open("xb") as f:f.truncate(512*MIB)
            plan="install.dunit nvme0n1 --plan-whole"
            apply="install.dunit nvme0n1 --apply-whole --yes"
            warning="Protected UEFI install: DUNIT-DATA"
        else:
            make_fixture.create(mode,templates);check_fixture.check(mode,"before")
            plan="install.dunit nvme0n1 --plan-free 10240" if mode=="free" else "install.dunit nvme0n1 --plan-partition 7"
            apply="install.dunit nvme0n1 --apply-plan --yes"
            warning="DUNIT-DATA slot="
        legacy="install.dunit nvme0n1 --yes"
        no="install.dunit nvme0n1 --cancel-plan"
        before=hashlib.file_digest((work/(mode+".img")).open("rb"),"sha256").hexdigest()
        run_case(work,iso,mode,mode+"-reject",manifest([legacy,plan,no],
            {legacy:["protected installation requires an explicit plan and confirmation"],plan:[PREVIEW],no:["Installer plan cancelled."]},
            [PREVIEW,warning,"protected installation requires an explicit plan and confirmation","Installer plan cancelled."],[VERIFIED,COMMITTED,SUCCESS]),accel)
        assert hashlib.file_digest((work/(mode+".img")).open("rb"),"sha256").hexdigest()==before
        run_case(work,iso,mode,mode+"-apply",manifest([plan,apply],{plan:[PREVIEW],apply:[VERIFIED,COMMITTED,SUCCESS]},
            [PREVIEW,warning,VERIFIED,COMMITTED,SUCCESS],["Persistent filesystem mounted at /persist","GPT commit failed"]),accel)
        expect_disk(work,mode,bundle,True)
        run_case(work,iso,mode,mode+"-reopen",manifest([INIT,DENY,PROOF,CAT,FSCK,"exit"],
            {INIT:["[PBC-GEN] new empty control","pbc: protected transaction completed; no OS activation"],DENY:["touch: /var/pbc/denied: EACCES"],CAT:["native-protected-boot"],FSCK:["[fsck.dunit] verdict=clean"],"exit":["[INSTALLED-SESSION] stopped pid=","exit=0"]},
            [BASE,"[PBC-GEN] new empty control","touch: /var/pbc/denied: EACCES","native-protected-boot","[fsck.dunit] verdict=clean","[INSTALLED-SESSION] stopped pid="],
            ["[DUNIT-ROOT] recovery persist=volatile reason=",COMMITTED]),accel,installed=True)
        expect_disk(work,mode,bundle,False)
        run_case(work,iso,mode,mode+"-cold-again",manifest([CAT,DENY,FSCK,"exit"],{CAT:["native-protected-boot"],DENY:["touch: /var/pbc/denied: EACCES"],FSCK:["[fsck.dunit] verdict=clean"],"exit":["[INSTALLED-SESSION] stopped pid=","exit=0"]},
            [BASE,"native-protected-boot","touch: /var/pbc/denied: EACCES","[fsck.dunit] verdict=clean"],["[DUNIT-ROOT] recovery persist=volatile reason=",COMMITTED]),accel,installed=True)
        expect_disk(work,mode,bundle,False)
    if "whole" in modes:
        test_missing_or_corrupt_assets(work,bundle,accel)
    print("[PROTECTED-INSTALLER] actual native install, cold boots and isolation verified",flush=True)


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--iso",type=Path,required=True)
    p.add_argument("--bundle",type=Path,required=True)
    p.add_argument("--workdir",type=Path,default=ROOT/"build/protected-install")
    p.add_argument("--accel",choices=("tcg","kvm"),default="tcg")
    p.add_argument("--modes",nargs="+",choices=("whole","free","selected"),default=["whole","free","selected"])
    args=p.parse_args()
    args.workdir.mkdir(parents=True,exist_ok=True)
    work=Path(tempfile.mkdtemp(prefix="protected-",dir=args.workdir.resolve()))
    print("disposable images and logs:",work,flush=True)
    test(work,args.iso.resolve(strict=True),args.bundle.resolve(strict=True),args.accel,args.modes)
