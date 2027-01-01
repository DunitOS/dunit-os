#!/usr/bin/env python3
"""Verify UEFI preservation installation on disposable regular NVMe images only."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from fixtures.preserve_install import make_fixture, check_fixture

ROOT=Path(__file__).resolve().parents[1]
FATAL=["[PANIC]","[USER-FAULT]"]
VERIFIED="[INSTALL-PRESERVE] full ESP and filesystem verified"
COMMITTED="[INSTALL-PRESERVE] both GPT copies committed; PMBR unchanged"
PREVIEW="This preview made no writes."
UNSUPPORTED="selected partition is protected"
SUCCESS="Dunit OS installed successfully (preserving mode, UEFI)"
EXTENT="Authorized extent first-LBA=2097152 last-LBA=23068671"
APPLY="install.dunit nvme0n1 --apply-plan --yes"
RETRY="install.dunit nvme0n1  --apply-plan --yes"
PLAN_FREE="install.dunit nvme0n1 --plan-free 10240"
PLAN_SELECTED="install.dunit nvme0n1 --plan-partition 7"
FSCK="exec /app/fsck_dunit"
BOOT=["[BOOT] firmware=UEFI","[NVME] registered nvme0n1","[TERM-007] Starting main loop"]

def digest(path,skip=0):
    with path.open("rb") as f:
        f.seek(skip)
        return hashlib.file_digest(f,"sha256").hexdigest()

def markers(commands, waits, required, forbidden):
    return {"run":{"cmd":commands,"command_actions":{c:[{"wait_marker":m,"timeout":420 if m==VERIFIED else 60} for m in ms] for c,ms in waits.items()}},
        "required":[*BOOT,*required],"forbidden":[*FATAL,*forbidden]}

def run_case(work,iso,mode,name,manifest,accel,installed=False):
    disk=work/(mode+".img")
    assert disk.is_file() and not disk.is_symlink() and disk.parent==work
    m=work/(name+"-markers.json");m.write_text(json.dumps(manifest,indent=2)+"\n")
    args=[sys.executable,str(ROOT/"tools/qemu_test.py"),"--uefi","--accel",accel,"--cpus","2","--mem","512M","--qmp-transport","stdio",
        "--boot-timeout","180","--timeout","720","--cmd-timeout","420","--post-boot-delay","1","--settle","1",
        "--markers-file",str(m),"--workdir",str(work/(name+"-run")),"--json"]
    if installed:
        args += ["--disk",str(disk),"--disk-bus","nvme","--screenshot",str(work/(name+".ppm"))]
    else:
        args += ["--iso",str(iso),"--qemu-arg=-drive",
            "--qemu-arg="+f"if=none,id=nvm,file={disk},format=raw",
            "--qemu-arg=-device","--qemu-arg=nvme,id=nvme0,serial=DUNITPRESERVE",
            "--qemu-arg=-device","--qemu-arg=nvme-ns,bus=nvme0,drive=nvm,nsid=1,logical_block_size=512,physical_block_size=4096"]
    with (work/(name+"-result.json")).open("w") as out,(work/(name+".stderr")).open("w") as err:
        subprocess.run(args,cwd=ROOT,stdout=out,stderr=err,check=True)
    assert json.loads((work/(name+"-result.json")).read_text())["ok"]

def test(work,iso,accel):
    make_fixture.ROOT=work;check_fixture.ROOT=work
    templates={i:make_fixture.template(i) for i in make_fixture.SLOTS}
    for mode in ("free","selected","stale"):
        make_fixture.create(mode,templates)
        check_fixture.check(mode,"before")
    esp=work/"installer-esp.img"
    subprocess.run(["xorriso","-osirrox","on","-indev",str(iso),"-extract","/boot/installer-esp.img",str(esp)],check=True)
    expected=digest(work/"free.img")
    run_case(work,iso,"free","reject",markers(
        [PLAN_FREE,"install.dunit nvme0n1 --apply-plan","install.dunit nvme0n1 --plan-partition 1",APPLY],
        {PLAN_FREE:[PREVIEW],"install.dunit nvme0n1 --apply-plan":["preserving installation requires explicit --yes after preview"],
         "install.dunit nvme0n1 --plan-partition 1":[UNSUPPORTED],APPLY:["no current preserving plan; preview first"]},
        [EXTENT,PREVIEW,"preserving installation requires explicit --yes after preview",UNSUPPORTED,"no current preserving plan; preview first"],
        [VERIFIED,COMMITTED,SUCCESS]),accel)
    assert digest(work/"free.img")==expected,"preview or rejected command changed disk"
    stale=work/"stale.img";before=digest(stale,512)
    run_case(work,iso,"stale","stale",markers(
        [PLAN_FREE,"blkwrite nvme0n1 0",APPLY,RETRY],
        {PLAN_FREE:[PREVIEW],"blkwrite nvme0n1 0":["nvme0n1 lba=0 written=512"], APPLY:["disk or GPT changed since preview; no GPT commit"], RETRY:["no current preserving plan; preview first"]},
        [PREVIEW,"nvme0n1 lba=0 written=512","disk or GPT changed since preview; no GPT commit","no current preserving plan; preview first"],
        [VERIFIED,COMMITTED,SUCCESS]),accel)
    with stale.open("rb") as f:assert f.read(512).startswith(b"DUNIT-BLOCK-STORAGE-V1")
    assert digest(stale,512)==before,"stale-plan refusal wrote beyond intentional fixture mutation"
    for mode,c,slot,warning in [("free",PLAN_FREE,3,"Only previously unallocated disk space will be used."),
                                ("selected",PLAN_SELECTED,7,"WARNING: all contents of selected partition 7")]:
        proof=f"preserve-{mode}-10GiB"
        run_case(work,iso,mode,mode,markers(
            [c,APPLY,"echo "+proof+" > /persist/proof","cat /persist/proof",FSCK],
            {c:[PREVIEW],APPLY:[VERIFIED,COMMITTED,SUCCESS],"cat /persist/proof":[proof],FSCK:["verdict=clean"]},
            [EXTENT,PREVIEW,warning,"Existing ESP and all neighboring partitions will be preserved.",VERIFIED,COMMITTED,SUCCESS,proof,"verdict=clean"],
            ["GPT commit failed","target payload verification failed"]),accel)
        check_fixture.check(mode,"after",esp)
        run_case(work,iso,mode,mode+"-reopen",markers(
            ["lsblk","cat /persist/proof",FSCK],{"cat /persist/proof":[proof],FSCK:["verdict=clean"]},
            [f"[BOOT-GPT] candidate device=nvme0n1 partition={slot} start=2228224","[DUNITFS] auto-mounted nvme0n1 kind=system at /persist",proof,"verdict=clean"],
            [COMMITTED,SUCCESS]),accel,installed=True)
        check_fixture.check(mode,"after",esp)
    print("[PRESERVE-INSTALL] 2 actual 10 GiB installs, direct UEFI boots, full non-target hashes, protected ESP, confirmation and stale-plan rejection verified")

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--iso",type=Path,required=True,help="verified Minimal live installer ISO")
    parser.add_argument("--workdir",type=Path,default=ROOT/"build/preserve-install")
    parser.add_argument("--accel",choices=("tcg","kvm"),default="tcg")
    args=parser.parse_args()
    iso=args.iso.resolve(strict=True)
    if not iso.is_file():raise RuntimeError("ISO must be a regular file")
    parent=args.workdir.resolve();parent.mkdir(parents=True,exist_ok=True)
    work=Path(tempfile.mkdtemp(prefix="preserving-",dir=parent))
    print("disposable images and logs:",work,flush=True)
    test(work,iso,args.accel)
if __name__=="__main__":main()
