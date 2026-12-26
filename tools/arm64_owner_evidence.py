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

NEW_FORBIDDEN = ("[ARM-APP-OWNER]", "[ARM-APP-PEER]", "[ARM-APP-CWD]", "[ARM-APP-GRANT]", "[ARM-APP-GRANT-DUP]", "[ARM-APP-SLEEP]", "[ARM-APP-SLEEP-SUMMARY]", "[ARM-APP-WAITSET]", "[ARM-APP-WAITSET-SUMMARY]", "[ARM-APP-POLL]", "[ARM-APP-POLL-SUMMARY]", "[ARM-APP-TIMER]", "[ARM-APP-ABORT]",
                 "[ARM-SYSTEM-FACTS]", "[ARM-WAIT-OWNER]", "[ARM-WAIT-RESULT]", "[ARM-WAIT-EFAULT]", "[Green Tea] ARM private child wait:")
NAMES = ("native_cwd_scope", "arm64_pid_scope", "native_system_facts", "arm64_registered_clock", "arm64_child_wait", "arm64_scoped_file", "arm64_scoped_dup", "arm64_scoped_fcntl", "arm64_registered_wait_set", "arm64_registered_poll", "arm64_registered_sleep")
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


def build_fixture(root, base, out, evidence, name, binary=None):
    binary = binary or name
    command = ["cargo", "rustc", "--locked", "--release", "--manifest-path",
               str(root/"tools/fixtures"/name/"Cargo.toml"), "--bin", binary,
               "--target", USER_TARGET, "-Z", "build-std=core,alloc",
               "-Z", "build-std-features=compiler-builtins-mem", "--",
               "-C", "link-arg=-z", "-C", "link-arg=max-page-size=0x1000",
               "-C", "link-arg=-z", "-C", "link-arg=noexecstack"]
    target = base/"target-fixtures"
    run_logged(command, root, evidence/f"build-{binary}.log", env=cargo_env(target))
    dest = out/f"{binary}.elf"
    shutil.copyfile(target/USER_TARGET/"release"/binary,dest)
    check(dest.read_bytes(), architecture="aarch64")
    return dest


def pack(root, base, out, evidence, name, mode, elf, archive, selector=None, peer=None, child=None):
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
    if child:
        modules.append(("static-app-child-selector.txt","dunit-private-static-app-child",child,"static-app-child"))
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


def verified_captures(root, name, serial):
    import struct
    spec=importlib.util.spec_from_file_location("owner_verify",root/"tools/fixtures"/name/"verify_log.py")
    mod=importlib.util.module_from_spec(spec); spec.loader.exec_module(mod)
    result=mod.verify(serial)
    if name=="arm64_pid_scope":
        ids,_=result
        payloads=[b"PID1"+identity.to_bytes(4,"little")+b"native" for identity in ids]
    elif name=="arm64_registered_clock":
        ids,values=result
        payloads=[struct.pack("<4sIQQ6s",b"CLK1",identity,first,last,b"actual")
                  for identity,(first,last) in zip(ids,values)]
    elif name in ("arm64_scoped_file","arm64_scoped_dup","arm64_scoped_fcntl"):
        tag={"arm64_scoped_file":b"GRNT","arm64_scoped_dup":b"DUP2","arm64_scoped_fcntl":b"FCNT"}[name]
        payloads=[struct.pack("<4sI16s6s",tag,identity,b"0123456789ABCDEF",b"stdin!")
                  for identity in result]
    elif name in ("arm64_registered_sleep","arm64_registered_wait_set","arm64_registered_poll"):
        # The independent fixture validator already checks the actual owner ID,
        # exact requested delays, hardware wake generations and payload bytes.
        return [l for l in serial.splitlines() if l.startswith("[ARM-APP-CAPTURE]")]
    elif name=="arm64_child_wait":
        parent,child,_,_=result
        payloads=[b"CHLD"+child.to_bytes(4,"little")+b"wait!",
                  b"PARN"+parent.to_bytes(4,"little")+child.to_bytes(4,"little")
                  +(0).to_bytes(4,"little")+(37).to_bytes(4,"little")+b"wait!"]
    else: raise ValueError("unrecognized independently verified capture")
    captures=[]
    for payload in payloads:
        captures += [f"[ARM-APP-CAPTURE] stdout bytes={len(payload)} hex="+payload.hex(),
                     "[ARM-APP-CAPTURE] stderr bytes=0 hex="]
    return captures


def run_case(root,out,evidence,name,mode,gic,image,marker,archive,*,watchdog_mode=None,sleep_budget=False):
    enabled=mode=="private"
    case=evidence/f"{name}-{mode}-gic{gic}"
    case.mkdir()
    boot=json.loads((root/"tools/arm64_boot_markers.json").read_text())
    content=read_archive(archive.read_bytes())
    exact=(f"[Green Tea] DUNITRD1 archive validated; files={len(content)}",
           f"[Green Tea] AArch64 archive ELF map/copy/permissions/destroy: images={sum(p.startswith('/app/') for p in content)}")
    queue=PRIVATE_QUEUE_PREFIX+(" 7" if name=="native_system_facts" else " 5")+QUEUE_SUFFIX
    required=boot["required"]+list(exact)+[f"[Green Tea] ARM IRQ armed: GICv{gic}"]
    forbidden=list(boot["forbidden"])
    if not (enabled and watchdog_mode in ("hung","cap")):
        forbidden += ["[ARM-APP-FAIL]"]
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
    if enabled and name in ("arm64_pid_scope","arm64_registered_clock","arm64_child_wait","arm64_scoped_file","arm64_scoped_dup","arm64_scoped_fcntl","arm64_registered_wait_set","arm64_registered_poll","arm64_registered_sleep"):
        # The harness initially checks prefix, then independently compare every
        # exact captured byte against the actual selected registry's IDs.
        spec["required"]=[m for m in spec["required"] if not m.startswith("[ARM-APP-CAPTURE]")]
        spec["required"]+=verified_captures(root,name,serial)
    if enabled and name=="native_system_facts": verify_facts(serial)
    if enabled and sleep_budget:
        verify=importlib.util.spec_from_file_location("sleep_budget_verify",root/"tools/fixtures/arm64_registered_sleep/budget_job.py")
        mod=importlib.util.module_from_spec(verify); verify.loader.exec_module(mod)
        mod.verify(serial)
        spec["required"]=[m for m in spec["required"] if not m.startswith("[ARM-APP-CAPTURE]")]
        spec["required"] += [l for l in serial.splitlines() if l.startswith("[ARM-APP-CAPTURE]")]
    if enabled and watchdog_mode:
        # Only the deliberately selected hung/cap cases allow the specified
        # private failure. They must prove the real IRQ or exact finite trap
        # bound and post-drop resource reclaim, not a successful synthetic exit.
        verify=importlib.util.spec_from_file_location("watchdog_verify",root/"tools/fixtures/arm64_app_watchdog/verify_log.py")
        mod=importlib.util.module_from_spec(verify); verify.loader.exec_module(mod)
        mod.verify(serial,watchdog_mode)
        if watchdog_mode=="positive":
            captured=[l for l in serial.splitlines() if l.startswith("[ARM-APP-CAPTURE]")]
            spec["required"]=[m for m in spec["required"] if not m.startswith("[ARM-APP-CAPTURE]")]
            spec["required"]+=captured
    verify_result(report,image,serial,spec,archive_exact=exact,queue_exact=queue)
    from check_arm_wait_proof import verify as verify_wait_proof
    (case/"wait-proof.txt").write_text(verify_wait_proof(serial)+"\n")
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
        for name in (*NAMES,"arm64_app_watchdog"):
            extra.extend(p for p in (root/"tools/fixtures"/name).rglob("*")
                         if p.is_file() and not p.is_symlink() and "target" not in p.parts
                         and "__pycache__" not in p.parts)
        result["owner_inputs_sha256"]={str(p.relative_to(root)):digest(p) for p in sorted(extra)}
        for name in NAMES:
            selector=peer=child=None
            if name=="arm64_child_wait":
                elf=build_fixture(root,base,out,evidence,name,"arm64_wait_parent")
                child_elf=build_fixture(root,base,out,evidence,name,"arm64_wait_child")
                result["fixtures"]["arm64_wait_child"]=digest(child_elf)
            else:
                elf=build_fixture(root,base,out,evidence,name)
            result["fixtures"][name]=digest(elf)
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
                args=["--parent",str(elf),"--child",str(child_elf)] if name=="arm64_child_wait" else ["--elf",str(elf)]
                run_logged([sys.executable,str(root/"tools/fixtures"/name/"make_job.py"),
                            *args,"--out-dir",str(job)],root,evidence/f"job-{name}.log")
                archive=job/"root-archive.bin";selector=job/"selector.txt"
                marker=json.loads((job/"markers.json").read_text())
                if name=="arm64_child_wait":
                    child=job/"child-selector.txt"
                    path="/app/native_wait_parent";input_path="/assets/wait-input.bin"
                    contents={path:elf.read_bytes(),"/app/native_wait_child":child_elf.read_bytes(),input_path:b"wait!"}
                    text=f"DUNIT-PRIVATE-STATIC-APP-1\n{path}\n{input_path}\n".encode()
                    if child.read_bytes()!=f"DUNIT-PRIVATE-STATIC-APP-1\n/app/native_wait_child\n{input_path}\n".encode():
                        raise RuntimeError("unexpected child scope selector")
                elif name=="arm64_registered_clock":
                    peer=job/"peer-selector.txt"
                    path="/app/native_registered_clock";input_path="/assets/clock-input.bin"
                    contents={path:elf.read_bytes(),input_path:b"actual"}
                    text=f"DUNIT-PRIVATE-STATIC-APP-1\n{path}\n{input_path}\n".encode()
                elif name in ("arm64_scoped_file","arm64_scoped_dup","arm64_scoped_fcntl"):
                    peer=job/"peer-selector.txt"
                    path="/app/"+{"arm64_scoped_file":"native_scoped_file","arm64_scoped_dup":"native_scoped_dup","arm64_scoped_fcntl":"native_scoped_fcntl"}[name]
                    input_path="/assets/grant-input.bin"
                    contents={path:elf.read_bytes(),input_path:b"stdin!",
                              "/work/data":b"0123456789ABCDEF","/work/secret":b"deny",
                              "/work/nested/file":b"deny","/outside/data":b"outside"}
                    text=f"DUNIT-PRIVATE-STATIC-APP-3\n{path}\n{input_path}\n/work\n/work/data\n".encode()
                elif name in ("arm64_registered_wait_set","arm64_registered_poll"):
                    peer=job/"peer-selector.txt"
                    path,input_path=("/app/registered_wait_set","/assets/wait-input.bin") if name=="arm64_registered_wait_set" else ("/app/registered_poll","/assets/poll-input.bin")
                    contents={path:elf.read_bytes(),input_path:b"stdin!",
                              "/work/data":b"0123456789ABCDEF","/outside/data":b"denied"}
                    text=f"DUNIT-PRIVATE-STATIC-APP-3\n{path}\n{input_path}\n/work\n/work/data\n".encode()
                elif name=="arm64_registered_sleep":
                    peer=job/"peer-selector.txt"
                    path="/app/registered_sleep";input_path="/assets/sleep-input.bin"
                    contents={path:elf.read_bytes(),input_path:b"sleep!"}
                    text=f"DUNIT-PRIVATE-STATIC-APP-1\n{path}\n{input_path}\n".encode()
                elif name=="arm64_pid_scope":
                    peer=job/"peer-selector.txt"
                    path="/app/native_pid_scope";input_path="/assets/pid-input.bin"
                    contents={path:elf.read_bytes(),input_path:b"native"}
                    text=f"DUNIT-PRIVATE-STATIC-APP-1\n{path}\n{input_path}\n".encode()
                else:
                    path="/app/native_cwd_scope";input_path="/assets/cwd-input.bin"
                    contents={path:elf.read_bytes(),input_path:b"cwd123","/work/nested/file":b"data","/work-other/file":b"outside"}
                    text=f"DUNIT-PRIVATE-STATIC-APP-2\n{path}\n{input_path}\n/work\n".encode()
                if read_archive(archive.read_bytes())!=contents:
                    raise RuntimeError("unexpected owner archive inputs")
                if selector.read_bytes()!=text or (peer and peer.read_bytes()!=text):
                    raise RuntimeError("unexpected scope selector")
            images={}
            for mode in ("default","private"):
                image,hashes=pack(root,base,out,evidence,name,mode,elf,archive,selector,peer,child)
                images[mode]=image;result["images"][name+"-"+mode]=hashes
            a,b=(result["images"][name+"-"+m] for m in ("default","private"))
            if {k:v for k,v in a.items() if k!="/boot/kernel.elf"}!={k:v for k,v in b.items() if k!="/boot/kernel.elf"}:
                raise RuntimeError("different private/default inputs")
            for mode,gic in (("default",2),("private",2),("private",3)):
                result["cases"][f"{name}-{mode}-gic{gic}"]=run_case(root,out,evidence,name,mode,gic,images[mode],marker,archive)
                save()
        name="registered-sleep-budget"
        elf=build_fixture(root,base,out,evidence,"arm64_registered_sleep","arm64_registered_sleep_budget")
        result["fixtures"]["arm64_registered_sleep_budget"]=digest(elf)
        job=out/name
        run_logged([sys.executable,str(root/"tools/fixtures/arm64_registered_sleep/budget_job.py"),"build",
                    "--elf",str(elf),"--out-dir",str(job)],root,evidence/f"job-{name}.log")
        archive=job/"root-archive.bin";selector=job/"selector.txt"
        path="/app/registered_sleep_budget";input_path="/assets/sleep-input.bin"
        if read_archive(archive.read_bytes())!={path:elf.read_bytes(),input_path:b"sleep!"} or selector.read_bytes()!=f"DUNIT-PRIVATE-STATIC-APP-1\n{path}\n{input_path}\n".encode():
            raise RuntimeError("unexpected sleep budget archive or selector")
        marker=json.loads((job/"markers.json").read_text())
        images={}
        for mode in ("default","private"):
            image,hashes=pack(root,base,out,evidence,name,mode,elf,archive,selector)
            images[mode]=image;result["images"][name+"-"+mode]=hashes
        a,b=(result["images"][name+"-"+m] for m in ("default","private"))
        if {k:v for k,v in a.items() if k!="/boot/kernel.elf"}!={k:v for k,v in b.items() if k!="/boot/kernel.elf"}:
            raise RuntimeError("different sleep budget default/private inputs")
        for mode,gic in (("default",2),("private",2),("private",3)):
            result["cases"][f"{name}-{mode}-gic{gic}"]=run_case(root,out,evidence,name,mode,gic,images[mode],marker,archive,sleep_budget=True)
            save()
        for budget_mode,binary in (("positive","arm64_entry_budget"),
                                   ("hung","arm64_hung_app"),("cap","arm64_trap_limit_app")):
            name="watchdog-"+budget_mode
            elf=build_fixture(root,base,out,evidence,"arm64_app_watchdog",binary)
            result["fixtures"][binary]=digest(elf)
            job=out/name
            run_logged([sys.executable,str(root/"tools/fixtures/arm64_app_watchdog/make_job.py"),
                        "--elf",str(elf),"--mode",budget_mode,"--out-dir",str(job)],root,evidence/f"job-{name}.log")
            archive=job/"root-archive.bin";selector=job/"selector.txt"
            path="/app/entry_budget_"+budget_mode; input_path="/assets/budget-input.bin"
            if read_archive(archive.read_bytes())!={path:elf.read_bytes(),input_path:b"watchdog"} or selector.read_bytes()!=f"DUNIT-PRIVATE-STATIC-APP-1\n{path}\n{input_path}\n".encode():
                raise RuntimeError("unexpected watchdog archive or selector")
            marker=json.loads((job/"markers.json").read_text())
            images={}
            for mode in ("default","private"):
                image,hashes=pack(root,base,out,evidence,name,mode,elf,archive,selector)
                images[mode]=image;result["images"][name+"-"+mode]=hashes
            a,b=(result["images"][name+"-"+m] for m in ("default","private"))
            if {k:v for k,v in a.items() if k!="/boot/kernel.elf"}!={k:v for k,v in b.items() if k!="/boot/kernel.elf"}:
                raise RuntimeError("different watchdog default/private inputs")
            for mode,gic in (("default",2),("private",2),("private",3)):
                result["cases"][f"{name}-{mode}-gic{gic}"]=run_case(root,out,evidence,name,mode,gic,images[mode],marker,archive,watchdog_mode=budget_mode)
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
