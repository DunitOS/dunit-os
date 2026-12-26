#!/usr/bin/env python3
"""Qualify actual registered ARM static app owners and truthful SystemStats refusal.

Requires the preceding successful private EL0 gate from the same source.
Never builds or qualifies a release image. Each new job receives identical
module bytes under the private and ordinary kernels.
"""
from __future__ import annotations

import argparse
import importlib.util
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

from arm64_el0_evidence import (ROOT, USER_TARGET, EL0_FORBIDDEN,
    PRIVATE_QUEUE_PREFIX, ROOT_FILE, ROOT_PAYLOAD, boot_command, cargo_env,
    digest, run_logged, source_state, verify_result, zip_evidence)
from boot_image_validation import extract_fat
from check_image_profile import read_archive
from check_userspace_elf import check

NEW_FORBIDDEN = ("[ARM-APP-OWNER]", "[ARM-APP-PEER]", "[ARM-APP-CWD]",
                 "[ARM-SYSTEM-FACTS]")
NAMES = ("native_cwd_scope", "arm64_pid_scope", "native_system_facts")
QUEUE_SUFFIX = " external fixtures; FIFO, stale generation rejected, retired; no scheduler"


def verify_source(root, base, provenance):
    if provenance.get("status") != "passed" or len(provenance.get("cases", {})) != 16:
        raise RuntimeError("preceding sixteen-case private EL0 gate not passed")
    old = provenance["source"]["inputs_sha256"]
    if source_state(root)["inputs_sha256"] != old:
        raise RuntimeError("base artifacts are not from current native source")
    for mode in ("private", "default"):
        if digest(base/f"kernel-{mode}.elf") != provenance["kernels"][mode]["sha256"]:
            raise RuntimeError("base kernel bytes changed")
    for f in ("probe", "fault", "timeout", "stack", "clock"):
        if digest(base/"fixtures"/f"{f}.elf") != provenance["fixtures"][f]["sha256"]:
            raise RuntimeError("base fixture bytes changed")
    if read_archive((base/"fixtures/root-archive.bin").read_bytes()) != {ROOT_FILE: ROOT_PAYLOAD}:
        raise RuntimeError("base archive changed")


def build_fixture(root, base, out, evidence, name):
    command = ["cargo", "rustc", "--locked", "--release", "--manifest-path",
               str(root/"tools/fixtures"/name/"Cargo.toml"), "--bin", name,
               "--target", USER_TARGET, "-Z", "build-std=core,alloc",
               "-Z", "build-std-features=compiler-builtins-mem", "--",
               "-C", "link-arg=-z", "-C", "link-arg=max-page-size=0x1000",
               "-C", "link-arg=-z", "-C", "link-arg=noexecstack"]
    target = base/"target-fixtures"
    run_logged(command, root, evidence/f"build-{name}.log", env=cargo_env(target))
    dest = out/f"{name}.elf"
    shutil.copyfile(target/USER_TARGET/"release"/name,dest)
    check(dest.read_bytes(), architecture="aarch64")
    return dest


def pack(root, base, out, evidence, name, mode, elf, archive, selector=None, peer=None):
    media = out/f"media-{name}-{mode}"
    loader = root/"limine/BOOTAA64.EFI"
    kernel = base/f"kernel-{mode}.elf"
    modules = [(f"{f}.elf", "dunit-el0-"+f, base/"fixtures"/f"{f}.elf",f)
               for f in ("probe","fault","timeout","stack")]
    if name == "native_system_facts":
        modules += [("clock.elf","dunit-el0-clock",base/"fixtures/clock.elf","clock"),
                    ("system_facts.elf","dunit-el0-system-facts",elf,"system-facts")]
    modules.append(("root-archive.bin","dunit-root-archive",archive,"archive"))
    if selector:
        modules.append(("static-app-selector.txt","dunit-private-static-app",selector,"static-app"))
    if peer:
        modules.append(("static-app-peer-selector.txt","dunit-private-static-app-peer",peer,"static-app-peer"))
    args = [arg for _,_,p,flag in modules for arg in ("--"+flag,str(p))]
    run_logged([sys.executable,str(root/"tools/arm64_el0_probe_image.py"),
                "--out-dir",str(media),"--loader",str(loader),"--kernel",str(kernel),*args],
               root,evidence/f"pack-{name}-{mode}.log")
    image = media/"arm64-el0-probe.img"
    config = ["timeout: 0","/Green Tea EL0 private fixture","    protocol: limine",
              "    path: boot():/boot/kernel.elf"]
    members = {"/EFI/BOOT/BOOTAA64.EFI":loader,"/boot/kernel.elf":kernel}
    for path,label,src,_ in modules:
        members["/boot/"+path]=src
        config += ["    module_path: boot():/boot/"+path,"    module_cmdline: "+label]
    hashes={}
    with tempfile.TemporaryDirectory(dir=media) as tmp:
        tmp=Path(tmp)
        for i,(path,src) in enumerate(members.items()):
            dst=tmp/str(i)
            if extract_fat(image,"::"+path,dst)!=src.read_bytes():
                raise RuntimeError("ESP member mismatch "+path)
            hashes[path]=digest(dst)
        dst=tmp/"config"
        if extract_fat(image,"::/limine.conf",dst).decode().splitlines()!=config:
            raise RuntimeError("unexpected module admission/config")
        hashes["/limine.conf"]=digest(dst)
        shutil.copyfile(dst,evidence/f"limine-{name}-{mode}.conf")
    return image,hashes


def verify_facts(serial):
    records=re.findall(r"^\[ARM-SYSTEM-FACTS\] actual PMM frame delta=(\d+) reclaimed; heap owned bytes (\d+) -> (\d+) -> (\d+); root files=(\d+) bytes=(\d+) handles (\d+) -> (\d+) -> (\d+); clock ticks (\d+) -> (\d+) hz=(\d+); no complete Process/IPC/NIC report$",serial,re.M)
    if len(records)!=1:
        raise RuntimeError("missing single actual SystemFacts report")
    frame,h0,h1,h2,files,size,f0,f1,f2,t0,t1,hz=map(int,records[0])
    if not (frame==4096 and 0<h0<h1 and h2==h0 and (files,size)==(1,64)
            and (f0,f1,f2)==(0,1,0) and t1>t0 and hz==100):
        raise RuntimeError("resource snapshot delta/clock accounting mismatch")


def pid_captures(root, serial):
    spec=importlib.util.spec_from_file_location("pid_verify",root/"tools/fixtures/arm64_pid_scope/verify_log.py")
    mod=importlib.util.module_from_spec(spec); spec.loader.exec_module(mod)
    ids,_=mod.verify(serial)
    captures=[]
    for identity in ids:
        payload=b"PID1"+identity.to_bytes(4,"little")+b"native"
        captures += ["[ARM-APP-CAPTURE] stdout bytes=14 hex="+payload.hex(),
                     "[ARM-APP-CAPTURE] stderr bytes=0 hex="]
    return captures


def run_case(root,out,evidence,name,mode,gic,image,marker,archive):
    enabled=mode=="private"
    case=evidence/f"{name}-{mode}-gic{gic}"
    case.mkdir()
    boot=json.loads((root/"tools/arm64_boot_markers.json").read_text())
    content=read_archive(archive.read_bytes())
    exact=(f"[Green Tea] DUNITRD1 archive validated; files={len(content)}",
           f"[Green Tea] AArch64 archive ELF map/copy/permissions/destroy: images={sum(p.startswith('/app/') for p in content)}")
    queue=PRIVATE_QUEUE_PREFIX+(" 7" if name=="native_system_facts" else " 5")+QUEUE_SUFFIX
    required=boot["required"]+list(exact)+[f"[Green Tea] ARM IRQ armed: GICv{gic}"]
    forbidden=boot["forbidden"]+["[ARM-APP-FAIL]"]
    if enabled:
        required += marker["required"]+[queue]
        forbidden += marker["forbidden"]
        ready=marker["run"]["ready_marker"]
    else:
        forbidden += list(EL0_FORBIDDEN)+list(NEW_FORBIDDEN)
        ready=boot["run"]["ready_marker"]
    spec={"run":{"ready_marker":ready},"required":list(dict.fromkeys(required)),
          "forbidden":list(dict.fromkeys(forbidden))}
    marker_path=case/"markers.json"
    marker_path.write_text(json.dumps(spec,indent=2)+"\n")
    work=out/"work"/case.name
    work.parent.mkdir(exist_ok=True)
    command=boot_command(root,image,work,marker_path,gic)
    (case/"command.json").write_text(json.dumps(command,indent=2)+"\n")
    before=digest(image)
    with (case/"result.json").open("x") as stdout,(case/"harness.log").open("x") as stderr:
        code=subprocess.run(command,cwd=root,stdout=stdout,stderr=stderr).returncode
    for file in ("qemu-serial.full.log","qemu-serial.log","qemu-stderr.log"):
        if (work/file).exists(): shutil.copyfile(work/file,case/file)
    if code: raise RuntimeError("native owner harness failed "+str(case))
    report=json.loads((case/"result.json").read_text())
    serial=(case/"qemu-serial.full.log").read_text()
    if Path(report["full_serial_log"]).resolve()!=(work/"qemu-serial.full.log").resolve():
        raise RuntimeError("unexpected serial identity")
    if enabled and name=="arm64_pid_scope":
        # The harness initially checks prefix, then independently compare every
        # exact captured byte against the actual selected registry's IDs.
        spec["required"]=[m for m in spec["required"] if not m.startswith("[ARM-APP-CAPTURE]")]
        spec["required"]+=pid_captures(root,serial)
    if enabled and name=="native_system_facts": verify_facts(serial)
    verify_result(report,image,serial,spec,archive_exact=exact,queue_exact=queue)
    if before!=digest(image): raise RuntimeError("owner ESP mutated")
    (work/"ovmf-vars.fd").unlink(missing_ok=True)
    print(f"[ARM-OWNER-EVIDENCE] {case.name} PASS",flush=True)
    return {"image_sha256":before,"serial_sha256":digest(case/"qemu-serial.full.log")}


def run(root,base,out):
    base=base.resolve();out=out.resolve()
    if not base.is_relative_to(root/"build") or not out.is_relative_to(root/"build"):
        raise ValueError("evidence directories must be beneath build/")
    out.mkdir(parents=True,exist_ok=False)
    evidence=out/"evidence"; evidence.mkdir()
    result={"status":"incomplete","cases":{},"images":{},"fixtures":{}}
    def save(): (evidence/"provenance.json").write_text(json.dumps(result,indent=2,sort_keys=True)+"\n")
    try:
        prov_path=base/"evidence/provenance.json"
        verify_source(root,base,json.loads(prov_path.read_text()))
        result["base_provenance_sha256"]=digest(prov_path)
        result["source"]=source_state(root)
        extra=[Path(__file__),root/"tools/arm64_system_facts_markers.json"]
        for name in NAMES:
            extra.extend(p for p in (root/"tools/fixtures"/name).rglob("*")
                         if p.is_file() and not p.is_symlink() and "target" not in p.parts
                         and "__pycache__" not in p.parts)
        result["owner_inputs_sha256"]={str(p.relative_to(root)):digest(p) for p in sorted(extra)}
        for name in NAMES:
            elf=build_fixture(root,base,out,evidence,name)
            result["fixtures"][name]=digest(elf)
            selector=peer=None
            if name=="native_system_facts":
                archive=base/"fixtures/root-archive.bin"
                marker=json.loads((root/"tools/arm64_system_facts_markers.json").read_text())
                # This combined media adds the existing external Clock ELF
                # to the standalone six-job SystemFacts fixture. Require the
                # specific additional Clock result and exactly seven jobs.
                standalone=PRIVATE_QUEUE_PREFIX+" 6"+QUEUE_SUFFIX
                if standalone not in marker["required"]:
                    raise RuntimeError("standalone SystemFacts queue contract changed")
                marker["required"].remove(standalone)
                marker["required"] += [PRIVATE_QUEUE_PREFIX+" 7"+QUEUE_SUFFIX,
                    "[Green Tea] ARM EL0 shared ClockGetTime: monotonic progress; EINVAL, UTC EOPNOTSUPP, four EFAULT; guest readback and no partial copy Exit(44)"]
            else:
                job=out/name
                run_logged([sys.executable,str(root/"tools/fixtures"/name/"make_job.py"),
                            "--elf",str(elf),"--out-dir",str(job)],root,evidence/f"job-{name}.log")
                archive=job/"root-archive.bin";selector=job/"selector.txt"
                peer=job/"peer-selector.txt" if name=="arm64_pid_scope" else None
                marker=json.loads((job/"markers.json").read_text())
                expected=(b"native" if peer else b"cwd123")
                path=("/app/native_pid_scope" if peer else "/app/native_cwd_scope")
                input_path=("/assets/pid-input.bin" if peer else "/assets/cwd-input.bin")
                contents={path:elf.read_bytes(),input_path:expected}
                if not peer: contents.update({"/work/nested/file":b"data","/work-other/file":b"outside"})
                if read_archive(archive.read_bytes())!=contents:
                    raise RuntimeError("unexpected owner archive inputs")
                text=(f"DUNIT-PRIVATE-STATIC-APP-{'1' if peer else '2'}\n{path}\n{input_path}\n"+("" if peer else "/work\n")).encode()
                if selector.read_bytes()!=text or (peer and peer.read_bytes()!=text):
                    raise RuntimeError("unexpected scope selector")
            images={}
            for mode in ("default","private"):
                image,hashes=pack(root,base,out,evidence,name,mode,elf,archive,selector,peer)
                images[mode]=image;result["images"][name+"-"+mode]=hashes
            a,b=(result["images"][name+"-"+m] for m in ("default","private"))
            if {k:v for k,v in a.items() if k!="/boot/kernel.elf"}!={k:v for k,v in b.items() if k!="/boot/kernel.elf"}:
                raise RuntimeError("different private/default inputs")
            for mode,gic in (("default",2),("private",2),("private",3)):
                result["cases"][f"{name}-{mode}-gic{gic}"]=run_case(root,out,evidence,name,mode,gic,images[mode],marker,archive)
                save()
        result["status"]="passed"
    finally:
        save();zip_evidence(evidence,out/"arm64-owner-evidence.zip")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base",type=Path,default=ROOT/"build/arm64-el0-evidence")
    parser.add_argument("--out-dir",type=Path,default=ROOT/"build/arm64-owner-evidence")
    args=parser.parse_args()
    run(ROOT,args.base,args.out_dir)
