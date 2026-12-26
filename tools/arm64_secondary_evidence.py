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
VIRTUAL_FEATURE = "arm-secondary-mmu-probe"
VIRTUAL_PREFIX = "[Green Tea] ARM AP virtual affinity="
VIRTUAL_OOM = "[Green Tea] ARM AP temporary roots: bounded child PMM OOM rollback, borrowed pages retained, no remote publication OK"
AP_SYMBOLS = {"green_tea_arm_secondary_entry", "green_tea_arm_secondary_end"}


def marker_spec(root: Path, enabled: bool, cpus: int, gic: int, *, virtual=False) -> dict:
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
    return {"run": {"ready_marker": boot["run"]["ready_marker"]},
            "required": list(dict.fromkeys(required)), "forbidden": forbidden}


def verify_serial(serial: str, enabled: bool, cpus: int, gic: int, *, virtual=False) -> None:
    lines = serial.splitlines()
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


def kernel(root, out, evidence, enabled, *, virtual=False):
    name = "virtual" if virtual else ("secondary" if enabled else "default")
    env = cargo_env(out / "target-kernel")
    command = ["cargo", "build", "--locked", "--release", "--no-default-features", "--target", KERNEL_TARGET]
    if enabled:
        command += ["--features", VIRTUAL_FEATURE if virtual else FEATURE]
    run_logged(command, root / "kernel", evidence / f"build-{name}.log", env=env)
    elf = out / f"kernel-{name}.elf"
    lib = Path(env["CARGO_TARGET_DIR"]) / KERNEL_TARGET / "release/libkernel.a"
    run_logged(["ld.lld", "-m", "aarch64elf", "-T", str(root/"kernel/linker.ld"), "-z", "max-page-size=0x1000", "--gc-sections", "-o", str(elf), str(lib)], root, evidence/f"link-{name}.log")
    validate(elf, "aarch64")
    syms = {line.split()[-1] for line in subprocess.check_output(["nm", "-g", "--defined-only", str(elf)], text=True).splitlines() if line.split()}
    if syms & AP_SYMBOLS != (AP_SYMBOLS if enabled else set()):
        raise RuntimeError("secondary trampoline feature mismatch")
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
        prepare_limine(root)
        loader = root/"limine/BOOTAA64.EFI"
        check_efi(loader.read_bytes(), "aarch64")
        for enabled, virtual, cases in ((False,False,((1,2),(4,2))), (True,False,((4,2),(8,3))), (True,True,((4,2),(8,3)))):
            name = "virtual" if virtual else ("secondary" if enabled else "default")
            elf = kernel(root,out,evidence,enabled,virtual=virtual)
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
                spec = marker_spec(root,enabled,cpus,gic,virtual=virtual)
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
                verify_serial(serial,enabled,cpus,gic,virtual=virtual)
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
