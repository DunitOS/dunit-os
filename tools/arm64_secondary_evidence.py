#!/usr/bin/env python3
"""Opt-in native PSCI secondary boot/timer/off evidence; not an SMP scheduler."""
from __future__ import annotations
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

from arm64_el0_evidence import ROOT, KERNEL_TARGET, cargo_env, run_logged, zip_evidence
from boot_image_validation import check_efi, extract_fat
from check_kernel_elf import validate
from dual_arch_smoke import digest, prepare_limine

FEATURE = "arm-secondary-probe"
AP_PREFIX = "[Green Tea] ARM PSCI secondary "
FANOUT_FEATURE = "arm-secondary-fanout-probe"
FANOUT_PREFIX = "[Green Tea] ARM AP fanout "
EXTRA_FEATURES = ("", "arm-secondary-mailbox-probe", "arm-secondary-tlbi-probe",
                  "arm-secondary-async-irq-probe", "arm-secondary-rust-service-probe",
                  "arm-secondary-atomic-probe", "arm-secondary-child-pmm-probe",
                  "arm-secondary-el0-probe")
EXTRA_NAMES = ("", "mailbox", "tlbi", "async", "rust", "atomic", "child-pmm", "ap-el0")
EXTRA_PREFIXES = ("[Green Tea] ARM AP mailbox", "[Green Tea] ARM AP TLBI",
                  "[Green Tea] ARM AP async IRQ", "[Green Tea] ARM AP Rust service",
                  "[Green Tea] ARM AP atomic", "[Green Tea] ARM AP child PMM",
                  "[Green Tea] ARM AP EL0")
VIRTUAL_FEATURE = "arm-secondary-mmu-probe"
VIRTUAL_PREFIX = "[Green Tea] ARM AP virtual affinity="
VIRTUAL_OOM = "[Green Tea] ARM AP temporary roots: bounded child PMM OOM rollback, borrowed pages retained, no remote publication OK"
AP_SYMBOLS = {"green_tea_arm_secondary_entry", "green_tea_arm_secondary_end"}


def extra_markers(cpus, level):
    count=cpus-1
    required=[]
    if level>=1:
        required += [EXTRA_PREFIXES[0]+" replay: two real SGI1 deliveries per AP, duplicate generation rejected after one ACK, no timer/second reply, both OFF and exact PMM reclaim"]
        required += [EXTRA_PREFIXES[0]+f": generation={g} coherent per-AP commands and {count} hardware-directed SGI1 ACK/replies; preceding generation retired" for g in range(1,4)]
    if level>=2:
        required += [EXTRA_PREFIXES[1]+" broken abort: 2 actual breaks, broadcast TLBI, withheld make command, counter timeout, both OFF with invalid leaf observed and exact reclamation"]
        required += [EXTRA_PREFIXES[1]+f": generation={g} all {count} AP-local leaf edits acknowledged; BSP VMALLE1IS complete" for g in (1,2)]
        required += [EXTRA_PREFIXES[1]+f" affinity=0x{i:x}: actual old->fault->new RO/NX data access, ESR=0x96000007 FAR=0xffff800000040000 old/new PA=" for i in range(1,cpus)]
    if level>=3:
        required += [EXTRA_PREFIXES[2]+f" affinity=0x{i:x}: 4 actual EL1h vector IRQs, DAIF.I unmasked on entry, 31 GPR saved/restored, high SP/TPIDR verified" for i in range(1,cpus)]
    if level>=4:
        required += [EXTRA_PREFIXES[3]+f" affinity=0x{i:x}: 3 actual high-half no_std Rust command calls, callee PC=0xffff800000060" for i in range(1,cpus)]
    if level>=5:
        required += [EXTRA_PREFIXES[4]+f" affinity=0x{i:x}: ticket=" for i in range(1,cpus)]
        required += [EXTRA_PREFIXES[4]+f" contention: {count} APs actual counter-zero rendezvous, one winning CAS and {count-1} genuine stale CAS losers, unique tickets, all OFF and exact shared-page/PMM reclaim",
                     EXTRA_PREFIXES[4]+" incomplete barrier: 2 actual ON/ready, one Rust arrival and missing peer, bounded abort, zero tickets, both OFF and exact shared-page/PMM reclaim",
                     EXTRA_PREFIXES[4]+" shared-page OOM: real one-frame child pool, AP preparation refused before CPU_ON, untouched shared state and exact alias/PMM reclaim"]
    if level>=6:
        required += [EXTRA_PREFIXES[5]+f" affinity=0x{i:x}: actual unique physical frame=" for i in range(1,cpus)]
        required += [EXTRA_PREFIXES[5]+f": {count} concurrent APs allocated distinct real child frames, actual exhausted common pool, data readback, each release and exact child/global PMM reclaim",
                     EXTRA_PREFIXES[5]+" incomplete: 2 actual APs after atomic gen1, one real allocated/sentinel frame, missing peer bounded timeout, actual independent cleanup release, both OFF and exact child/global reclaim"]
    if level>=7:
        required += [EXTRA_PREFIXES[6]+f" affinity=0x{i:x}: actual SVC ESR=" for i in range(1,cpus)]
        required += [EXTRA_PREFIXES[6]+f" rejected affinity=0x{i:x}: actual unexpected SVC ESR=" for i in range(1,cpus)]
        required += [EXTRA_PREFIXES[6]+f": {count} actual independent user roots, SVC/resume, guard translation/RX write/NX fetch faults, each AP kernel root restored and OFF; exact private user/global PMM reclaim; no scheduler",
                     EXTRA_PREFIXES[6]+f" rejected admission: {count} actual unexpected SVCs, no resume, all AP kernel roots restored, all OFF and exact private user/global PMM reclaim",
                     EXTRA_PREFIXES[6]+" unpublished user-root OOM: actual shared mapper prefix rollback, no remote admission, exact PMM balance",
                     EXTRA_PREFIXES[6]+" cancellation: two actual prebuilt private user roots never selected on missing-peer deadline, untouched physical stacks, both OFF and exact reclaim"]
    return required


def verify_extra(lines,cpus,level):
    required=extra_markers(cpus,level)
    if any(sum(l.startswith(m) for l in lines)!=1 for m in required):
        raise RuntimeError("actual AP mailbox/TLBI/IRQ/Rust witness missing or duplicated")
    for p in EXTRA_PREFIXES[level:]:
        if any(l.startswith(p) for l in lines):
            raise RuntimeError("unexpected AP feature marker at lower feature level")
    if level>=1:
        rounds=[l for l in lines if l.startswith(EXTRA_PREFIXES[0]+": generation=")]
        if len(rounds)!=3 or [int(re.search(r"generation=(\d+)",l)[1]) for l in rounds]!=[1,2,3]:
            raise RuntimeError("actual AP mailbox generation replay or missing round")
    if level>=2:
        pattern=re.compile(r"\[Green Tea\] ARM AP TLBI affinity=0x([0-9a-f]+): actual old->fault->new RO/NX data access, ESR=0x96000007 FAR=0xffff800000040000 old/new PA=(0x[0-9a-f]+)/(0x[0-9a-f]+)")
        receipts=[pattern.fullmatch(l) for l in lines if l.startswith(EXTRA_PREFIXES[1]+" affinity=")]
        if len(receipts)!=cpus-1 or not all(receipts):
            raise RuntimeError("actual AP translation-fault/BBM evidence missing")
        frames=set()
        for i,m in enumerate(receipts,1):
            old,new=int(m[2],16),int(m[3],16)
            if int(m[1],16)!=i or old==new or min(old,new)<=0 or (old|new)&4095 or old in frames or new in frames:
                raise RuntimeError("old/new AP backing not distinct and simultaneously owned")
            frames.update((old,new))
        broadcasts=[i for i,l in enumerate(lines) if l.startswith(EXTRA_PREFIXES[1]+": generation=")]
        mailbox=[i for i,l in enumerate(lines) if l.startswith(EXTRA_PREFIXES[0]+": generation=")]
        if len(broadcasts)!=2 or not broadcasts[0]<mailbox[0]<broadcasts[1]<mailbox[1]<mailbox[2]:
            raise RuntimeError("broadcast TLBI not between break/fault/make generations")
    if level>=4:
        pattern=re.compile(r"\[Green Tea\] ARM AP Rust service affinity=0x([0-9a-f]+): 3 actual high-half no_std Rust command calls, callee PC=(0x[0-9a-f]+), isolated RX page/rights verified")
        receipts=[pattern.fullmatch(l) for l in lines if l.startswith(EXTRA_PREFIXES[3]+" affinity=")]
        if len(receipts)!=cpus-1 or not all(receipts):
            raise RuntimeError("AP Rust isolated code entry witness missing")
        for i,m in enumerate(receipts,1):
            pc=int(m[2],16)
            if int(m[1],16)!=i or not 0xffff800000060000<=pc<0xffff800000061000:
                raise RuntimeError("AP Rust did not enter isolated RX compute leaf")


    if level>=5:
        pattern=re.compile(r"\[Green Tea\] ARM AP atomic affinity=0x([0-9a-f]+): ticket=(\d+) stale-first-CAS=(\d+) retries=(\d+) actual Rust PC=(0x[0-9a-f]+)")
        receipts=[pattern.fullmatch(l) for l in lines if l.startswith(EXTRA_PREFIXES[4]+" affinity=")]
        if len(receipts)!=cpus-1 or not all(receipts):
            raise RuntimeError("actual AP CAS contention receipts missing")
        tickets=set(); winners=0
        for i,m in enumerate(receipts,1):
            ticket, stale, retries, pc=int(m[2]),int(m[3]),int(m[4]),int(m[5],16)
            if int(m[1],16)!=i or ticket in tickets or not 0xffff800000060000<=pc<0xffff800000061000:
                raise RuntimeError("atomic result identity/ticket/RX witness mismatch")
            if stale==0 and ticket==0:
                winners+=1
            elif stale!=1 or ticket==0 or retries<1:
                raise RuntimeError("atomic stale-CAS loser not proved")
            tickets.add(ticket)
        if winners!=1 or tickets!=set(range(cpus-1)):
            raise RuntimeError("atomic uniqueness/one first CAS winner mismatch")


    if level>=6:
        pattern=re.compile(r"\[Green Tea\] ARM AP child PMM affinity=0x([0-9a-f]+): actual unique physical frame=(0x[0-9a-f]+), sentinel=(0x[0-9a-f]+), pool exhausted while held and exact release, Rust PC=(0x[0-9a-f]+)")
        receipts=[pattern.fullmatch(l) for l in lines if l.startswith(EXTRA_PREFIXES[5]+" affinity=")]
        if len(receipts)!=cpus-1 or not all(receipts):
            raise RuntimeError("actual AP child PMM receipts missing")
        frames=set()
        for i,m in enumerate(receipts,1):
            frame,value,pc=(int(m[k],16) for k in (2,3,4))
            if int(m[1],16)!=i or frame in frames or frame==0 or frame&4095 or value!=(0x8ac5a38fc0cadd71^frame^((i-1)<<32)) or not 0xffff800000060000<=pc<0xffff800000061000:
                raise RuntimeError("common child physical frame/sentinel or RX witness mismatch")
            frames.add(frame)
    if level>=7:
        pattern=re.compile(r"\[Green Tea\] ARM AP EL0 affinity=0x([0-9a-f]+): actual SVC ESR=0x56000000 ELR=0x20000c, guard ESR=0x92000007 FAR=0x7ffffffee000, RX write ESR=0x9200004f FAR=0x200000, NX fetch ESR=0x8200000f FAR=0x7ffffffefff8; user root=(0x[0-9a-f]+) code/stack=(0x[0-9a-f]+)/(0x[0-9a-f]+), kernel root restored=(0x[0-9a-f]+), physical stack readback OK")
        reject=re.compile(r"\[Green Tea\] ARM AP EL0 rejected affinity=0x([0-9a-f]+): actual unexpected SVC ESR=0x56000001 ELR=0x20002c, no resume accepted, exact AP kernel root restored=(0x[0-9a-f]+), physical stack unchanged")
        ready=re.compile(r"\[Green Tea\] ARM AP fanout ready affinity=0x([0-9a-f]+) roots=(0x[0-9a-f]+)/0x[0-9a-f]+ arena=")
        receipts=[pattern.fullmatch(l) for l in lines if l.startswith(EXTRA_PREFIXES[6]+" affinity=")]
        rejects=[reject.fullmatch(l) for l in lines if l.startswith(EXTRA_PREFIXES[6]+" rejected affinity=")]
        roots=[ready.match(l) for l in lines if l.startswith(FANOUT_PREFIX+"ready affinity=")]
        if not (len(receipts)==len(rejects)==len(roots)==cpus-1 and all(receipts) and all(rejects) and all(roots)):
            raise RuntimeError("actual independent AP EL0/abort/root receipts missing")
        owned=set()
        for i,(m,r,k) in enumerate(zip(receipts,rejects,roots),1):
            user,code,stack,root=(int(m[j],16) for j in (2,3,4,5))
            vals=(user,code,stack,root)
            if int(m[1],16)!=i or int(r[1],16)!=i or int(k[1],16)!=i or int(r[2],16)!=root or int(k[2],16)!=root or len(set(vals))!=4 or any(v==0 or v&4095 or v in owned for v in vals):
                raise RuntimeError("actual EL0 distinct physical ownership or restored AP root mismatch")
            owned.update(vals)


def marker_spec(root: Path, enabled: bool, cpus: int, gic: int, *, virtual=False, fanout=False, level=0) -> dict:
    boot = json.loads((root / "tools/arm64_boot_markers.json").read_text())
    secondary = json.loads((root / "tools/arm64_secondary_markers.json").read_text())
    required = list(boot["required"]) + [f"[Green Tea] ARM CPU topology: enabled={cpus}", f"[Green Tea] ARM IRQ armed: GICv{gic}"]
    forbidden = list(dict.fromkeys(boot["forbidden"] + secondary["forbidden"] + ["[ARM-SECONDARY-FAIL]", "[Green Tea] ARM EL0"]))
    if enabled:
        required += [f"{AP_PREFIX}affinity=0x{i:x} EL1 physical stack/TPIDR verified;" for i in range(1, cpus)]
        required += [f"{AP_PREFIX}proof: powered on/off={cpus-1}", "local timer ACK/EOI and exact PMM reclaim; BSP-only runtime"]
    else:
        forbidden += [AP_PREFIX]
    if virtual:
        if not enabled: raise ValueError("virtual AP evidence needs secondary feature")
        required += [VIRTUAL_PREFIX+f"0x{i:x}:" for i in range(1,cpus)] + [VIRTUAL_OOM]
    else:
        forbidden += [VIRTUAL_PREFIX, VIRTUAL_OOM]
    if fanout:
        if not virtual: raise ValueError("fanout requires private virtual AP")
        required += [FANOUT_PREFIX+"ownership: bounded multi-job preparation OOM rollback; no CPU_ON, exact prefix/alias reclaim OK",
                     FANOUT_PREFIX+"abort: 2 actual ON/ready, withheld SGIs, counter timeout without ACK, both CPU_OFF and exact group reclaim OK",
                     FANOUT_PREFIX+f"barrier: {cpus-1} distinct high-half roots/stacks/handshakes, all firmware ON and GIC ready before any SGI",
                     FANOUT_PREFIX+f"complete: {cpus-1} simultaneously ON before directed SGIs, all actual high-half/SGI/timer witnesses and CPU_OFF, exact group PMM reclaim"]
        required += [FANOUT_PREFIX+f"ready affinity=0x{i:x} roots=" for i in range(1,cpus)]
    else:
        forbidden += [FANOUT_PREFIX]
    if level and not fanout: raise ValueError("extended AP mechanisms require fanout")
    required += extra_markers(cpus,level)
    forbidden += list(EXTRA_PREFIXES[level:])
    return {"run": {"ready_marker": boot["run"]["ready_marker"]},
            "required": list(dict.fromkeys(required)), "forbidden": forbidden}


def verify_serial(serial: str, enabled: bool, cpus: int, gic: int, *, virtual=False, fanout=False, level=0) -> None:
    lines = serial.splitlines()
    verify_extra(lines,cpus,level)
    virtual_records = [line for line in lines if line.startswith(VIRTUAL_PREFIX)]
    oom = [line for line in lines if line == VIRTUAL_OOM]
    if virtual:
        pattern = re.compile(r"\[Green Tea\] ARM AP virtual affinity=0x([0-9a-f]+): independent TTBR0/TTBR1, high RX PC/stack/TPIDR, AT guard and EL0 denial; GICv([23]) directed SGI1 ACK/EOI, token=0x([0-9a-f]+), private roots reclaimed; roots=(0x[0-9a-f]+)/(0x[0-9a-f]+) pc/sp/tpidr=(0x[0-9a-f]+)/(0x[0-9a-f]+)/(0x[0-9a-f]+) ipi_ticks=(\d+)")
        matches = [pattern.fullmatch(line) for line in virtual_records]
        if len(oom)!=1 or len(matches)!=cpus-1 or not all(matches):
            raise RuntimeError("actual AP virtual context or rollback evidence missing")
        for i,m in enumerate(matches,1):
            root0,root1,pc,sp,tpidr=[int(m[j],16) for j in range(4,9)]
            if (int(m[1],16)!=i or int(m[2])!=gic or int(m[3],16)!=1
                    or root0==root1 or min(root0,root1)<=0 or (root0|root1)&4095
                    or min(pc,sp,tpidr)<0xffff800000000000 or sp&15 or int(m[9])<=0):
                raise RuntimeError("native AP virtual translation or directed IPI mismatch")
    elif virtual_records or oom:
        raise RuntimeError("unexpected virtual AP evidence")
    fanout_lines=[line for line in lines if line.startswith(FANOUT_PREFIX)]
    if fanout:
        if not virtual: raise RuntimeError("fanout without virtual AP qualification")
        ready_pattern=re.compile(r"\[Green Tea\] ARM AP fanout ready affinity=0x([0-9a-f]+) roots=(0x[0-9a-f]+)/(0x[0-9a-f]+) arena=(0x[0-9a-f]+) BSP handshake=(0x[0-9a-f]+) target_mask=(0x[0-9a-f]+)")
        ready=[ready_pattern.fullmatch(l) for l in fanout_lines if l.startswith(FANOUT_PREFIX+"ready affinity=")]
        markers=marker_spec(ROOT,True,cpus,gic,virtual=True,fanout=True)["required"]
        expected=[l for l in markers if l.startswith(FANOUT_PREFIX) and "ready affinity=" not in l]
        if len(ready)!=cpus-1 or not all(ready) or any(fanout_lines.count(l)!=1 for l in expected):
            raise RuntimeError("fanout readiness/abort/barrier witnesses incomplete")
        positions=[lines.index(l) for l in expected]
        ready_positions=[lines.index(m[0]) for m in ready]
        # OOM before abort before barrier, every entry after barrier and before
        # first actual virtual completion; final summary follows retirements.
        if not positions[0]<positions[1]<positions[2]<min(ready_positions)<=max(ready_positions)<lines.index(virtual_records[0])<positions[3]:
            raise RuntimeError("simultaneous AP readiness not before fanout completion")
        roots=set();arenas=set();handshakes=set();masks=set()
        for i,(r,v) in enumerate(zip(ready,matches),1):
            ident,root0,root1,arena,alias,mask=[int(r[j],16) for j in range(1,7)]
            if ident!=i or (root0,root1)!=(int(v[4],16),int(v[5],16)) or root0 in roots or root1 in roots or root0==root1 or arena in arenas or alias in handshakes or min(arena,alias)<=0 or (arena|alias)&4095:
                raise RuntimeError("AP reused root/arena/coherent handshake while peers live")
            if gic==2 and (not mask or mask&(mask-1) or mask in masks) or gic==3 and mask!=0:
                raise RuntimeError("invalid or duplicate directed SGI target")
            roots.update((root0,root1));arenas.add(arena);handshakes.add(alias);masks.add(mask)
    elif fanout_lines:
        raise RuntimeError("unexpected fanout in normal or sequential mode")
    records = [line for line in lines if line.startswith(AP_PREFIX+"affinity=")]
    summary = [line for line in lines if line.startswith(AP_PREFIX+"proof:")]
    if not enabled:
        if records or summary:
            raise RuntimeError("ordinary kernel started a private secondary")
        return
    if len(records) != cpus-1 or len(summary) != 1:
        raise RuntimeError("incorrect number of native AP receipts")
    affinities = []
    for line in records:
        m = re.fullmatch(r"\[Green Tea\] ARM PSCI secondary affinity=0x([0-9a-f]+) EL1 physical stack/TPIDR verified; GICv([23]) timer ACK/EOI intid=(\d+) ticks=(\d+); CPU_OFF confirmed, frames reclaimed", line)
        if not m or int(m[2]) != gic or int(m[3]) != 27 or int(m[4]) <= 0:
            raise RuntimeError("actual AP timer or power-off proof missing")
        affinities.append(int(m[1],16))
    if affinities != list(range(1,cpus)) or not summary[0].startswith(f"{AP_PREFIX}proof: powered on/off={cpus-1} firmware=") or not summary[0].endswith("; local timer ACK/EOI and exact PMM reclaim; BSP-only runtime"):
        raise RuntimeError("AP identity/retirement receipts disagree")


def kernel(root, out, evidence, enabled, *, virtual=False, fanout=False, level=0):
    name = EXTRA_NAMES[level] if level else ("fanout" if fanout else ("virtual" if virtual else ("secondary" if enabled else "default")))
    env = cargo_env(out / "target-kernel")
    command = ["cargo", "build", "--locked", "--release", "--no-default-features", "--target", KERNEL_TARGET]
    if enabled:
        command += ["--features", EXTRA_FEATURES[level] if level else (FANOUT_FEATURE if fanout else (VIRTUAL_FEATURE if virtual else FEATURE))]
    run_logged(command, root / "kernel", evidence / f"build-{name}.log", env=env)
    elf = out / f"kernel-{name}.elf"
    lib = Path(env["CARGO_TARGET_DIR"]) / KERNEL_TARGET / "release/libkernel.a"
    run_logged(["ld.lld", "-m", "aarch64elf", "-T", str(root/"kernel/linker.ld"), "-z", "max-page-size=0x1000", "--gc-sections", "-o", str(elf), str(lib)], root, evidence/f"link-{name}.log")
    validate(elf, "aarch64")
    syms = {line.split()[-1] for line in subprocess.check_output(["nm", "-g", "--defined-only", str(elf)], text=True).splitlines() if line.split()}
    if syms & AP_SYMBOLS != (AP_SYMBOLS if enabled else set()):
        raise RuntimeError("secondary trampoline feature mismatch")
    if level>=4:
        objdump=shutil.which("llvm-objdump")
        if not objdump:
            sysroot=Path(subprocess.check_output(["rustc","--print","sysroot"],text=True).strip())
            host=next(l.split(": ",1)[1] for l in subprocess.check_output(["rustc","-vV"],text=True).splitlines() if l.startswith("host: "))
            objdump=str(sysroot/"lib/rustlib"/host/"bin/llvm-objdump")
        guard={4:"test_arm_secondary_compute_elf.py",5:"test_arm_secondary_atomic_elf.py",6:"test_arm_secondary_child_pmm_elf.py",7:"test_arm_secondary_child_pmm_elf.py"}[level]
        run_logged([sys.executable,str(root/"tools"/guard),str(elf),"--objdump",objdump],root,evidence/f"{name}-compute-elf.log")
        if level==7:
            run_logged([sys.executable,str(root/"tools/test_arm_secondary_el0_elf.py"),str(elf)],root,evidence/"ap-el0-vector-elf.log")
    return elf


def run(root, out):
    out = out.resolve()
    if not out.is_relative_to(root/"build") or out == root/"build":
        raise ValueError("output must be a fresh directory below build/")
    out.mkdir(parents=True, exist_ok=False)
    evidence = out / "evidence"
    evidence.mkdir()
    summary = {"status":"incomplete", "cases":{}, "kernels":{}}
    try:
        run_logged([sys.executable,str(root/"tools/test_arm_smp_dt.py")],root,evidence/"host-topology.log")
        run_logged([sys.executable,str(root/"tools/test_arm_secondary_compute.py")],root,evidence/"host-rust-compute.log")
        run_logged([sys.executable,str(root/"tools/test_arm_secondary_atomic.py")],root,evidence/"host-rust-atomic.log")
        prepare_limine(root)
        loader = root/"limine/BOOTAA64.EFI"
        check_efi(loader.read_bytes(), "aarch64")
        modes=[(False,False,False,0,((1,2),(4,2))), (True,False,False,0,((4,2),(8,3))), (True,True,False,0,((4,2),(8,3))), (True,True,True,0,((4,2),(8,3)))]
        modes += [(True,True,True,level,((4,2),(8,3))) for level in range(1,8)]
        for enabled, virtual, fanout, level, cases in modes:
            name = EXTRA_NAMES[level] if level else ("fanout" if fanout else ("virtual" if virtual else ("secondary" if enabled else "default")))
            elf = kernel(root,out,evidence,enabled,virtual=virtual,fanout=fanout,level=level)
            summary["kernels"][name] = digest(elf)
            media = out/f"media-{name}"
            run_logged([sys.executable,str(root/"tools/arm64_boot_image.py"),"--out-dir",str(media),"--loader",str(loader),"--kernel",str(elf)],root,evidence/f"pack-{name}.log")
            image = media/"arm64-early.img"
            for path,source in (("::/boot/kernel.elf",elf),("::/EFI/BOOT/BOOTAA64.EFI",loader)):
                with tempfile.TemporaryDirectory(dir=media) as tmp:
                    if extract_fat(image,path,Path(tmp)/"member") != source.read_bytes():
                        raise RuntimeError("secondary ESP member differs")
            image_sha = digest(image)
            for cpus,gic in cases:
                label = f"{name}-{cpus}-gic{gic}"
                case = evidence/label; case.mkdir()
                work = out/"work"/label
                spec = marker_spec(root,enabled,cpus,gic,virtual=virtual,fanout=fanout,level=level)
                marker = case/"markers.json"; marker.write_text(json.dumps(spec,indent=2)+"\n")
                cmd = [sys.executable,str(root/"tools/qemu_test.py"),"--arch","aarch64","--disk",str(image),"--uefi","--accel","tcg","--qmp-transport","stdio","--cpus",str(cpus),"--qemu-arg=-machine",f"--qemu-arg=gic-version={gic}","--markers-file",str(marker),"--workdir",str(work),"--post-boot-delay","0","--boot-timeout","180","--timeout","240","--json"]
                (case/"command.json").write_text(json.dumps(cmd)+"\n")
                with (case/"result.json").open("x") as stdout,(case/"harness.log").open("x") as stderr:
                    ret = subprocess.run(cmd,cwd=root,stdout=stdout,stderr=stderr).returncode
                for f in ("qemu-serial.full.log","qemu-serial.log","qemu-stderr.log"):
                    if (work/f).is_file(): shutil.copyfile(work/f,case/f)
                result = json.loads((case/"result.json").read_text())
                if ret or not result.get("ok") or not result.get("markers_checked") or result.get("missing_markers")!=[] or result.get("forbidden_hits")!=[] or digest(image)!=image_sha:
                    raise RuntimeError(f"{label}: native secondary marker/media mismatch")
                serial = (case/"qemu-serial.full.log").read_text()
                verify_serial(serial,enabled,cpus,gic,virtual=virtual,fanout=fanout,level=level)
                from check_arm_wait_proof import verify as verify_wait_proof
                (case/"wait-proof.txt").write_text(verify_wait_proof(serial)+"\n")
                summary["cases"][label] = {"iso_sha256":image_sha,"result_sha256":digest(case/"result.json"),"serial_sha256":digest(case/"qemu-serial.full.log")}
                (work/"ovmf-vars.fd").unlink(missing_ok=True)
                print(f"[ARM-SECONDARY-EVIDENCE] {label} PASS",flush=True)
        summary["status"]="passed"
    finally:
        (evidence/"provenance.json").write_text(json.dumps(summary,indent=2)+"\n")
        zip_evidence(evidence,out/"arm64-secondary-evidence.zip")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--out-dir", type=Path, default=ROOT/"build/arm64-secondary-evidence")
    run(ROOT,p.parse_args().out_dir)
