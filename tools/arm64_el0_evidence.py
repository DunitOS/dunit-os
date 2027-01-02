#!/usr/bin/env python3
"""Opt-in AArch64 private EL0 evidence; never a production/release image.

Build both feature and default kernels from this checkout, compile external
libdunit ELF fixtures, inspect the actual ESP bytes and boot each kernel on
GICv2/GICv3. The default kernel receives the *same* private module bytes and
must never execute them. The normal dual-architecture lane is unchanged.
"""
from __future__ import annotations

import argparse
from dataclasses import dataclass
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import zipfile

from boot_image_validation import check_efi, extract_fat
from check_image_profile import read_archive
from check_kernel_elf import validate
from check_userspace_elf import check
from dual_arch_smoke import ROOT, LIMINE_COMMIT, LIMINE_HASHES, digest, prepare_limine
from image_profile import load_profile
from qemu_test import resolve_aavmf

KERNEL_TARGET = "aarch64-unknown-none"
USER_TARGET = "aarch64-unknown-none-softfloat"
FEATURE = "arm-el0-probe"
# These are private bootloader module labels, not installed apps/ABI services.
@dataclass(frozen=True)
class Fixture:
    slot: str
    crate: str
    binary: str

    @property
    def label(self) -> str:
        return "dunit-el0-" + self.slot.replace("_", "-")

    def manifest(self, root: Path) -> Path:
        return root / ("userspace/private" if self.slot == "vm_fault" else "tools/fixtures") / self.crate / "Cargo.toml"


FIXTURES = (
    Fixture("probe", "arm64_native_call", "arm64_native_call"),
    Fixture("fault", "arm64_el0_guard", "arm64_el0_fault"),
    Fixture("timeout", "arm64_el0_guard", "arm64_el0_timeout"),
    Fixture("stack", "arm64_el0_stack", "arm64_el0_stack"),
    Fixture("clock", "arm64_clock_service", "arm64_clock_service"),
    Fixture("read", "arm64_read_service", "arm64_read_service"),
    Fixture("write", "arm64_write_service", "arm64_write_service"),
    Fixture("file_meta", "arm64_file_meta", "arm64_file_meta"),
    Fixture("vm_fault", "arm64_vm_fault_probe", "arm64_vm_fault_probe"),
)
SWITCH_FIXTURES = (Fixture("switch_a", "arm64_switch_pair", "arm64_switch_a"),
                   Fixture("switch_b", "arm64_switch_pair", "arm64_switch_b"))
SLEEP_FIXTURES = (Fixture("sleep_a", "arm64_sleep_pair", "arm64_sleep_a"),
                  Fixture("sleep_b", "arm64_sleep_pair", "arm64_sleep_b"))
DESCRIPTOR_FIXTURE = Fixture("descriptor_scope", "arm64_descriptor_scope", "arm64_descriptor_scope")
ALL_FIXTURES = FIXTURES + SWITCH_FIXTURES + SLEEP_FIXTURES + (DESCRIPTOR_FIXTURE,)
PRIVATE_SYMBOLS = {"green_tea_arm_enter_el0", "GREEN_TEA_ARM_ACTIVE"}
EL0_FORBIDDEN = ("[Green Tea] ARM EL0", "[ARM-EL0-FAIL]", "[Green Tea] ARM private VFS static application:", "[ARM-APP-CAPTURE]", "[ARM-APP-FAIL]", "[Green Tea] ARM two native roots:", "[Green Tea] ARM two-root native switches:", "[ARM-SWITCH-FAIL]", "[Green Tea] ARM private read-only Fsck:", "[ARM-APP-FD]", "[Green Tea] ARM native blocked deadlines:", "[Green Tea] ARM sleep native roots:", "[ARM-SLEEP-FAIL]", "[Green Tea] ARM task registry prepared:", "[Green Tea] ARM task registry retired:", "[Green Tea] ARM native task registry:", "[Green Tea] ARM sleep task registry:", "[Green Tea] ARM sleep task registry retired:")
PRIVATE_QUEUE_PREFIX = "[Green Tea] ARM EL0 common runnable queue:"
# Eight external fixture ELFs and one intentional repeat of the SVC fixture.
# Generic queue markers cannot qualify an omitted or duplicated job.
PRIVATE_QUEUE_EXACT = (PRIVATE_QUEUE_PREFIX + " 9 external fixtures; FIFO, stale generation rejected, retired; no scheduler")
# The private Read fixture uses precisely this ordinary root file. Check its
# complete archive, not only the pathname or a marker matching a prefix.
ROOT_FILE = "/assets/native-read-proof.bin"
ROOT_PAYLOAD = bytes(range(1, 65))
ARCHIVE_EXACT = ("[Green Tea] DUNITRD1 archive validated; files=1",
                 "[Green Tea] AArch64 archive ELF map/copy/permissions/destroy: images=0")
ARCHIVE_REQUIRED = (*ARCHIVE_EXACT,
    "[ARM-INITRD] shared immutable store: files=1 payload=64 bytes",
    "[ARM-MEMFS] common root backend: files=1 payload=64 bytes",
    "[ARM-VFS] shared read-only namespace: files=1 payload=64 bytes; root identity+relative paths+exact readback OK",
    "[ARM-VFS] independent cursors, read_at, retained/pinned descriptions, failed mutation+no leaks; bounded ELF files=0 PASS",
    "[ARM-VFS-OWNER] real open descriptions=1 dup/inherit/partial rollback/transfer accounting/last close/pin lifetime PASS")


def run_logged(command: list[str], cwd: Path, log: Path, *, env=None) -> None:
    log.parent.mkdir(parents=True, exist_ok=True)
    with log.open("x") as output:
        output.write(json.dumps(command) + "\n")
        output.flush()
        code = subprocess.run(command, cwd=cwd, env=env, stdout=output,
                              stderr=subprocess.STDOUT).returncode
    if code:
        raise RuntimeError(f"command failed ({code}); inspect {log}")


def cargo_env(target: Path) -> dict:
    return {**os.environ, "CARGO_TARGET_DIR": str(target)}


def check_private_symbols(kernel: Path, enabled: bool) -> list[str]:
    symbols = subprocess.check_output(["nm", "-g", "--defined-only", str(kernel)], text=True)
    found = {line.split()[-1] for line in symbols.splitlines() if line.split()} & PRIVATE_SYMBOLS
    if found != (PRIVATE_SYMBOLS if enabled else set()):
        raise RuntimeError(f"{kernel}: private EL0 entry/continuation feature mismatch: {found}")
    return sorted(found)


def build_kernel(root: Path, out: Path, evidence: Path, enabled: bool) -> tuple[Path, dict]:
    name = "private" if enabled else "default"
    env = cargo_env(out / "target-kernel")
    command = ["cargo", "build", "--locked", "--release", "--no-default-features", "--target", KERNEL_TARGET]
    if enabled:
        command += ["--features", FEATURE]
    run_logged(command, root / "kernel", evidence / f"build-kernel-{name}.log", env=env)
    result = out / f"kernel-{name}.elf"
    archive = Path(env["CARGO_TARGET_DIR"]) / KERNEL_TARGET / "release/libkernel.a"
    run_logged(["ld.lld", "-m", "aarch64elf", "-T", str(root / "kernel/linker.ld"),
                "-z", "max-page-size=0x1000", "--gc-sections", "-o", str(result), str(archive)],
               root, evidence / f"link-kernel-{name}.log")
    geometry = validate(result, "aarch64")
    return result, {"sha256": digest(result), "features": [FEATURE] if enabled else [],
                    "private_symbols": check_private_symbols(result, enabled), "elf": geometry}


def build_fixtures(root: Path, out: Path, evidence: Path) -> tuple[dict[str, Path], dict]:
    paths, checked = {}, {}
    target = out / "target-fixtures"
    payload = out / "fixtures"
    payload.mkdir()
    for fixture in ALL_FIXTURES:
        command = ["cargo", "rustc", "--locked", "--release", "--manifest-path", str(fixture.manifest(root)),
                   "--bin", fixture.binary, "--target", USER_TARGET, "-Z", "build-std=core,alloc",
                   "-Z", "build-std-features=compiler-builtins-mem", "--", "-C", "link-arg=-z",
                   "-C", "link-arg=max-page-size=0x1000", "-C", "link-arg=-z", "-C", "link-arg=noexecstack"]
        run_logged(command, root, evidence / f"build-{fixture.slot}.log", env=cargo_env(target))
        path = payload / f"{fixture.slot}.elf"
        shutil.copyfile(target / USER_TARGET / "release" / fixture.binary, path)
        checked[fixture.slot] = {"sha256": digest(path), "module_label": fixture.label,
                                 "elf": check(path.read_bytes(), architecture="aarch64")}
        paths[fixture.slot] = path
    return paths, checked


def verify_root_archive(data: bytes) -> None:
    if read_archive(data) != {ROOT_FILE: ROOT_PAYLOAD}:
        raise ValueError("unexpected private Read root archive contents")


def build_root_archive(root: Path, out: Path, evidence: Path) -> tuple[Path, dict]:
    archive = out / "fixtures/root-archive.bin"
    run_logged([sys.executable, str(root / "tools/fixtures/arm64_read_service/make_archive.py"), str(archive)],
               root, evidence / "build-root-archive.log")
    verify_root_archive(archive.read_bytes())
    return archive, {"sha256": digest(archive), "files": 1, "payload_bytes": len(ROOT_PAYLOAD)}


def verify_config(config: bytes, selected=FIXTURES, *, static_app=False, fsck_volume=False) -> None:
    lines = config.decode("utf-8").splitlines()
    # Audit exact label/path pairing and the normal kernel path, independent of
    # the packer. An extra or substituted module must never count as proof.
    expected = ["timeout: 0", "/Green Tea EL0 private fixture", "    protocol: limine",
                "    path: boot():/boot/kernel.elf"]
    archive_after = "stack" if static_app else "read"
    selector_written = False
    for fixture in selected:
        if static_app and fixture.slot == "switch_a":
            expected += ["    module_path: boot():/boot/static-app-selector.txt", "    module_cmdline: dunit-private-static-app"]
            selector_written = True
        expected += [f"    module_path: boot():/boot/{fixture.slot}.elf", f"    module_cmdline: {fixture.label}"]
        if fixture.slot == archive_after:
            # The existing packer places the read-only root archive before
            # the optional unmounted MemFS Write fixture. Audit that order.
            expected += ["    module_path: boot():/boot/root-archive.bin", "    module_cmdline: dunit-root-archive"]
    if static_app and not selector_written:
        expected += ["    module_path: boot():/boot/static-app-selector.txt", "    module_cmdline: dunit-private-static-app"]
    if fsck_volume:
        expected += ["    module_path: boot():/boot/fsck-volume.bin", "    module_cmdline: dunit-private-fsck-volume"]
    if lines != expected:
        raise RuntimeError("unexpected private module config")


def build_media(root: Path, out: Path, evidence: Path, kernel: Path,
                fixtures: dict[str, Path], archive: Path, name: str, *, selected=FIXTURES, selector=None, volume=None) -> tuple[Path, dict]:
    loader = root / "limine/BOOTAA64.EFI"
    check_efi(loader.read_bytes(), "aarch64")
    directory = out / f"media-{name}"
    run_logged([sys.executable, str(root / "tools/arm64_el0_probe_image.py"), "--out-dir", str(directory),
                "--loader", str(loader), "--kernel", str(kernel)] +
               [arg for fixture in selected for arg in ("--" + fixture.slot.replace("_", "-"), str(fixtures[fixture.slot]))] +
               ["--archive", str(archive)] + (["--static-app", str(selector)] if selector else []) + (["--fsck-volume", str(volume)] if volume else []),
               root, evidence / f"pack-{name}.log")
    image = directory / "arm64-el0-probe.img"
    expected = {"/EFI/BOOT/BOOTAA64.EFI": loader, "/boot/kernel.elf": kernel,
                "/boot/root-archive.bin": archive}
    expected.update({f"/boot/{fixture.slot}.elf": fixtures[fixture.slot] for fixture in selected})
    if selector:
        expected["/boot/static-app-selector.txt"] = selector
    if volume:
        expected["/boot/fsck-volume.bin"] = volume
    readback = {}
    with tempfile.TemporaryDirectory(dir=directory) as tmp:
        scratch = Path(tmp)
        for index, (member, source) in enumerate(expected.items()):
            copied = scratch / str(index)
            if extract_fat(image, "::" + member, copied) != source.read_bytes():
                raise RuntimeError(f"{name} ESP actual bytes differ: {member}")
            readback[member] = digest(copied)
        config = scratch / "limine.conf"
        verify_config(extract_fat(image, "::/limine.conf", config), selected, static_app=selector is not None, fsck_volume=volume is not None)
        readback["/limine.conf"] = digest(config)
        shutil.copyfile(config, evidence / f"{name}-limine.conf")
    return image, {"sha256": digest(image), "readback": readback}


def marker_spec(root: Path, enabled: bool, gic: int) -> dict:
    boot = json.loads((root / "tools/arm64_boot_markers.json").read_text())
    private = json.loads((root / "tools/arm64_file_meta_markers.json").read_text())
    vm_fault = json.loads((root / "tools/arm64_el0_vm_fault_markers.json").read_text())
    required = boot["required"] + [f"[Green Tea] ARM IRQ armed: GICv{gic}", *ARCHIVE_REQUIRED]
    forbidden = boot["forbidden"] + private["forbidden"] + vm_fault["forbidden"] + ["[Green Tea] no ARM archive; bootstrap only"]
    if enabled:
        if PRIVATE_QUEUE_EXACT not in private["required"]:
            raise RuntimeError("FileMeta fixture marker set does not require the exact nine-job runnable queue")
        required += private["required"] + vm_fault["required"]
        ready = vm_fault["run"]["ready_marker"]
    else:
        forbidden += list(EL0_FORBIDDEN)
        ready = boot["run"]["ready_marker"]
    return {"run": {"ready_marker": ready}, "required": list(dict.fromkeys(required)),
            "forbidden": list(dict.fromkeys(forbidden))}


def boot_command(root: Path, image: Path, workdir: Path, markers: Path, gic: int) -> list[str]:
    return [sys.executable, str(root / "tools/qemu_test.py"), "--arch", "aarch64", "--disk", str(image),
            "--uefi", "--accel", "tcg", "--mem", "512M", "--cpus", "1", "--qmp-transport", "stdio",
            "--qemu-arg=-machine", f"--qemu-arg=gic-version={gic}",
            "--workdir", str(workdir), "--markers-file", str(markers), "--boot-timeout", "180",
            "--timeout", "300", "--post-boot-delay", "2", "--settle", "1", "--json"]


def verify_result(report: dict, image: Path, serial: str, spec: dict, *, archive_exact=ARCHIVE_EXACT, queue_exact=PRIVATE_QUEUE_EXACT) -> None:
    # qemu_test retains the field name "iso" for its --disk image too.
    if (report.get("ok") is not True or report.get("booted") is not True
            or report.get("markers_checked") is not True or type(report.get("exit_code")) is not int
            or report["exit_code"] != 0 or report.get("commands") != []
            or report.get("missing_markers") != [] or report.get("forbidden_hits") != []
            or not report.get("iso") or Path(report["iso"]).resolve() != image.resolve()):
        raise RuntimeError("no successful matching private ESP marker proof")
    # Verify the full captured UART transcript independently, including any
    # late private-execution marker following default boot's ready marker.
    if not serial or any(marker not in serial for marker in spec["required"]) \
            or any(marker in serial for marker in spec["forbidden"]):
        raise RuntimeError("actual UART log does not match required/forbidden markers")
    lines = serial.splitlines()
    if not set(archive_exact) <= set(lines):
        raise RuntimeError("actual ARM root/ELF manifest counts must match exactly")
    queue_lines = [line for line in lines if line.startswith(PRIVATE_QUEUE_PREFIX)]
    expected_queue = [queue_exact] if queue_exact in spec["required"] else []
    if queue_lines != expected_queue:
        raise RuntimeError("private runnable queue must report the exact job count once; default must report none")
    captures = [line for line in lines if line.startswith("[ARM-APP-CAPTURE]")]
    expected_capture = [marker for marker in spec["required"] if marker.startswith("[ARM-APP-CAPTURE]")]
    if captures != expected_capture:
        raise RuntimeError("actual static app capture differs from the exact expected stdout/stderr")
    switch_lines = [line for line in lines if line.startswith("[Green Tea] ARM two-root native switches:")]
    if any(marker.startswith("[Green Tea] ARM two-root native switches:") for marker in spec["required"]):
        witness = re.fullmatch(r"\[Green Tea\] ARM two-root native switches: yields=2/2 timer IRQs=(\d+)/(\d+) post-yield=(\d+)/(\d+) register-witness=(\d+)/(\d+) handoffs=(\d+) returns=(\d+)/(\d+); GPR/SIMD/TLS/RAM Exit\(51/52\), PMM reclaimed; no scheduler", switch_lines[0]) if len(switch_lines) == 1 else None
        if witness is None:
            raise RuntimeError("two-root native context witness missing or ambiguous")
        a,b,post_a,post_b,w_a,w_b,handoffs,ret_a,ret_b = map(int,witness.groups())
        if min(a,b,post_a,post_b,w_a,w_b,handoffs) == 0 or w_a > a or w_b > b or ret_a < a+3 or ret_b < b+3:
            raise RuntimeError("two-root witness did not verify live context and IRQ progress in each root")
    elif switch_lines:
        raise RuntimeError("unexpected two-root private execution")
    deadline_lines = [line for line in lines if line.startswith("[Green Tea] ARM native blocked deadlines:")]
    if any(marker.startswith("[Green Tea] ARM native blocked deadlines:") for marker in spec["required"]):
        summary = re.fullmatch(r"\[Green Tea\] ARM native blocked deadlines: Sleep blocks=2/1 wakes=2/1, other entries while A/B blocked=(\d+)/(\d+), real GIC IRQs=(\d+) quantum=(\d+) idle=(\d+) wake-during-peer=(\d+), returns=(\d+)/(\d+); guest monotonic elapsed and RAM, Exit\(53/54\), stale generations rejected, PMM reclaimed; no scheduler", deadline_lines[0]) if len(deadline_lines) == 1 else None
        if summary is None:
            raise RuntimeError("actual blocked deadline summary missing or ambiguous")
        a,b,irqs,quantum,idle,peer,ra,rb = map(int,summary.groups())
        wakes = [re.fullmatch(r"\[Green Tea\] ARM real deadline wake: slot=(\d+) generation=(\d+) deadline=(\d+) observed=(\d+)", line) for line in lines if line.startswith("[Green Tea] ARM real deadline wake:")]
        if len(wakes) != 3 or any(w is None for w in wakes):
            raise RuntimeError("exact three hardware wakes not observed")
        values = [tuple(map(int,w.groups())) for w in wakes]
        if (min(a,quantum,idle,peer,ra,rb) == 0 or not quantum+idle <= irqs <= quantum+idle+peer or sorted(x[0] for x in values) != [0,0,1]
                or len({x[1] for x in values}) != 3 or any(x[3] < x[2] for x in values)):
            raise RuntimeError("blocked task wake generation/deadline/IRQ proof incomplete")
    elif deadline_lines:
        raise RuntimeError("unexpected private blocked-deadline execution")
    registry_lines = [line for line in lines if line.startswith("[Green Tea] ARM task registry prepared:") or line.startswith("[Green Tea] ARM sleep task registry: id=")]
    if any(marker.startswith("[Green Tea] ARM task registry prepared:") for marker in spec["required"]):
        if len(registry_lines) != 2:
            raise RuntimeError("missing real task registry ownership witnesses")
        identities = []
        for line in registry_lines:
            match = re.fullmatch(r"\[Green Tea\] ARM (?:task registry prepared|sleep task registry): id=(\d+)/(\d+) roots=(0x[0-9a-f]+)/(0x[0-9a-f]+)",line)
            if not match or int(match[3],16) == int(match[4],16):
                raise RuntimeError("missing distinct actual roots for registered task pair")
            identities += [int(match[1]),int(match[2])]
        if len(set(identities)) != 4 or min(identities) == 0:
            raise RuntimeError("task identity reused")
        results = []
        for line in lines:
            if line.startswith("[Green Tea] ARM task registry retired:") or line.startswith("[Green Tea] ARM sleep task registry retired:"):
                match = re.fullmatch(r"\[Green Tea\] ARM (?:sleep )?task registry retired: id=(\d+) actual Exit\((\d+)\), result consumed after backing cleanup",line)
                if not match:
                    raise RuntimeError("task result published without resource cleanup")
                results.append((int(match[1]),int(match[2])))
        if len(results) != 4 or set(results) != set(zip(identities,(51,52,53,54))):
            raise RuntimeError("task result ownership or retirement mismatch")
    elif registry_lines:
        raise RuntimeError("unexpected private task registry execution")


def boot_case(root: Path, out: Path, evidence: Path, image: Path,
              enabled: bool, gic: int, *, prefix="", spec=None, archive_exact=ARCHIVE_EXACT, queue_exact=PRIVATE_QUEUE_EXACT) -> dict:
    name = f"{prefix}{'private' if enabled else 'default'}-gicv{gic}"
    case = evidence / name
    case.mkdir()
    workdir = out / "work" / name
    workdir.parent.mkdir(exist_ok=True)
    markers = case / "markers.json"
    spec = marker_spec(root, enabled, gic) if spec is None else spec
    markers.write_text(json.dumps(spec, indent=2) + "\n")
    command = boot_command(root, image, workdir, markers, gic)
    (case / "command.json").write_text(json.dumps(command, indent=2) + "\n")
    original = digest(image)
    with (case / "result.json").open("x") as stdout, (case / "harness.log").open("x") as stderr:
        code = subprocess.run(command, cwd=root, stdout=stdout, stderr=stderr).returncode
    for name_in in ("qemu-serial.full.log", "qemu-serial.log", "qemu-stderr.log"):
        src = workdir / name_in
        if src.is_file():
            shutil.copyfile(src, case / name_in)
    if code:
        raise RuntimeError(f"{name}: guest harness failed; inspect {case}")
    report = json.loads((case / "result.json").read_text())
    if not report.get("full_serial_log") or Path(report["full_serial_log"]).resolve() != (workdir / "qemu-serial.full.log").resolve():
        raise RuntimeError(f"{name}: mismatched full serial log")
    serial = (case / "qemu-serial.full.log").read_text()
    verify_result(report, image, serial, spec, archive_exact=archive_exact, queue_exact=queue_exact)
    from check_arm_wait_proof import verify as verify_wait_proof
    (case/"wait-proof.txt").write_text(verify_wait_proof(serial)+"\n")
    if digest(image) != original:
        raise RuntimeError(f"{name}: ESP bytes changed")
    # Firmware variables are disposable, while the verified complete UART and
    # result have already been copied into the evidence directory.
    (workdir / "ovmf-vars.fd").unlink(missing_ok=True)
    print(f"[ARM-EL0-EVIDENCE] {name} PASS {original}", flush=True)
    return {"image_sha256": original, "gic": gic, "private_feature": enabled,
            "result_sha256": digest(case / "result.json"), "serial_sha256": digest(case / "qemu-serial.full.log")}


STATIC_SELECTED = tuple(f for f in FIXTURES if f.slot in ("probe", "fault", "timeout", "stack", "vm_fault")) + SWITCH_FIXTURES + SLEEP_FIXTURES
FSCK_SELECTED = tuple(f for f in FIXTURES if f.slot in ("probe", "fault", "timeout", "stack"))
STATIC_QUEUE_EXACT = PRIVATE_QUEUE_PREFIX + " 5 external fixtures; FIFO, stale generation rejected, retired; no scheduler"
STATIC_INPUT_PATH = "/assets/private-static-input.txt"
STATIC_SELECTOR = b"DUNIT-PRIVATE-STATIC-APP-1\n/app/calc\n/assets/private-static-input.txt\n"


def static_marker_spec(root, job, enabled, gic, archive_exact, payload_bytes, app_count, *, switches=True):
    boot = json.loads((root / "tools/arm64_boot_markers.json").read_text())
    private = json.loads((job / "markers.json").read_text())
    required = boot["required"] + list(archive_exact) + [
        f"[Green Tea] ARM IRQ armed: GICv{gic}",
        f"[ARM-INITRD] shared immutable store: files={app_count + 1} payload={payload_bytes} bytes",
        f"[ARM-MEMFS] common root backend: files={app_count + 1} payload={payload_bytes} bytes",
        f"[ARM-VFS] shared read-only namespace: files={app_count + 1} payload={payload_bytes} bytes; root identity+relative paths+exact readback OK",
        f"[ARM-VFS] independent cursors, read_at, retained/pinned descriptions, failed mutation+no leaks; bounded ELF files={app_count} PASS",
        f"[ARM-VFS-OWNER] real open descriptions={app_count + 1} dup/inherit/partial rollback/transfer accounting/last close/pin lifetime PASS",
    ]
    forbidden = boot["forbidden"] + private["forbidden"] + ["[Green Tea] no ARM archive; bootstrap only"]
    if enabled:
        stdout = (job / "expected-stdout.txt").read_bytes()
        capture = f"[ARM-APP-CAPTURE] stdout bytes={len(stdout)} hex={stdout.hex()}"
        if STATIC_QUEUE_EXACT not in private["required"] or capture not in private["required"]:
            raise RuntimeError("static app marker set does not include exact queue and captured output")
        required += private["required"] + ["[ARM-APP-FD] common descriptor table: 3 authentic slot bindings retired; stale identities rejected; no Process"]
        if switches:
            required += ["[Green Tea] ARM two native roots:", "[Green Tea] ARM two-root native switches: yields=2/2 timer IRQs=", "GPR/SIMD/TLS/RAM Exit(51/52), PMM reclaimed; no scheduler", "register-witness="]
            required += ["[Green Tea] ARM native blocked deadlines: Sleep blocks=2/1 wakes=2/1, other entries while A/B blocked=", "[Green Tea] ARM native peer runs:", "[Green Tea] ARM real deadline wake: slot=0 generation=", "[Green Tea] ARM real deadline wake: slot=1 generation="]
            forbidden += ["[ARM-SWITCH-FAIL]", "[ARM-SLEEP-FAIL]"]
            required += ["[Green Tea] ARM task registry prepared:", "[Green Tea] ARM task registry retired:", "[Green Tea] ARM native task registry:", "[Green Tea] ARM sleep task registry: id=", "[Green Tea] ARM sleep task registry retired:", "[Green Tea] ARM sleep task registry: typed identity wait tokens, Blocked/Ready and one-shot exit; actual resources reclaimed; no public PID"]
            ready = "[Green Tea] ARM native blocked deadlines:"
        else:
            ready = private["run"]["ready_marker"]
    else:
        forbidden += list(EL0_FORBIDDEN)
        ready = boot["run"]["ready_marker"]
    return {"run": {"ready_marker": ready}, "required": list(dict.fromkeys(required)),
            "forbidden": list(dict.fromkeys(forbidden))}


def build_static_job(root, out, evidence):
    run_logged(["make", "userspace-aarch64-minimal"], root, evidence / "build-static-minimal.log")
    apps = root / "build/architectures/aarch64/userspace"
    job = out / "static-job"
    run_logged([sys.executable, str(root / "tools/fixtures/arm64_static_app/make_job.py"),
                "--apps-root", str(apps), "--out-dir", str(job), "--with-vm-fault"],
                root, evidence / "build-static-job.log")
    programs = load_profile("minimal", "aarch64")["apps"]
    expected = {f"/app/{program}": (apps / program).read_bytes() for program in programs}
    for elf in expected.values():
        check(elf, architecture="aarch64")
    expected[STATIC_INPUT_PATH] = (job / "input.txt").read_bytes()
    archive = job / "root-archive.bin"
    selector = job / "selector.txt"
    if read_archive(archive.read_bytes()) != expected or selector.read_bytes() != STATIC_SELECTOR:
        raise RuntimeError("actual static app archive or selector differs from its checked inputs")
    app_count = len(programs)
    payload = sum(map(len, expected.values()))
    archive_exact = (f"[Green Tea] DUNITRD1 archive validated; files={len(expected)}",
                     f"[Green Tea] AArch64 archive ELF map/copy/permissions/destroy: images={app_count}")
    for filename in ("expected-stdout.txt", "input.txt", "selector.txt", "markers.json"):
        shutil.copyfile(job / filename, evidence / ("static-" + filename))
    return job, archive, selector, archive_exact, payload, app_count, {
        "archive_sha256": digest(archive), "selector_sha256": digest(selector), "files": len(expected),
        "payload_bytes": payload, "apps_sha256": {name: digest(apps / name) for name in programs},
        "expected_stdout_sha256": digest(job / "expected-stdout.txt")}


FSCK_CASES = ((2, "clean", 2), (2, "degraded", 3), (3, "clean", 3), (3, "unrecoverable", 2))
FSCK_SELECTOR = b"DUNIT-PRIVATE-STATIC-APP-1\n/app/fsck_dunit\n/assets/private-static-input.txt\n"


def build_fsck_job(root, out, evidence, version, variant):
    name = f"fsck-v{version}-{variant}"
    job = out / name
    apps = root / "build/architectures/aarch64/userspace"
    run_logged([sys.executable, str(root / "tools/fixtures/arm64_fsck_app/make_job.py"),
                "--apps-root", str(apps), "--out-dir", str(job), "--version", str(version), "--variant", variant],
                root, evidence / f"build-{name}.log")
    programs = load_profile("minimal", "aarch64")["apps"]
    expected = {f"/app/{program}": (apps / program).read_bytes() for program in programs}
    for elf in expected.values():
        check(elf, architecture="aarch64")
    expected[STATIC_INPUT_PATH] = b"diagnostic job\n"
    archive, selector, volume = (job / n for n in ("root-archive.bin", "selector.txt", "volume.bin"))
    if read_archive(archive.read_bytes()) != expected or selector.read_bytes() != FSCK_SELECTOR:
        raise RuntimeError("actual fsck app archive or selector differs from checked inputs")
    volume_sha = digest(volume)
    if (job / "volume.sha256").read_text().split()[0] != volume_sha or volume.stat().st_size != (512 if version == 2 else 2048) * 512:
        raise RuntimeError("fsck snapshot generator volume hash or size mismatch")
    for filename in ("expected-stdout.txt", "selector.txt", "volume.sha256", "markers.json"):
        shutil.copyfile(job / filename, evidence / (name + "-" + filename))
    count = len(programs)
    exact = (f"[Green Tea] DUNITRD1 archive validated; files={len(expected)}",
             f"[Green Tea] AArch64 archive ELF map/copy/permissions/destroy: images={count}")
    record = {"archive_sha256": digest(archive), "selector_sha256": digest(selector), "volume_sha256": volume_sha,
              "files": len(expected), "volume_size": volume.stat().st_size,
              "expected_stdout_sha256": digest(job / "expected-stdout.txt")}
    return name, job, archive, selector, volume, exact, sum(map(len, expected.values())), count, record


def build_descriptor_job(root, out, evidence, elf):
    job = out / "descriptor-job"
    run_logged([sys.executable, str(root / "tools/fixtures/arm64_descriptor_scope/make_job.py"),
                "--elf", str(elf), "--out-dir", str(job)], root, evidence / "build-descriptor-job.log")
    (job / "expected-stdout.txt").write_bytes(b"fd123")
    (job / "expected-stderr.txt").write_bytes(b"separate stderr")
    archive, selector = (job / n for n in ("root-archive.bin", "selector.txt"))
    expected = {"/app/descriptor_scope": elf.read_bytes(), "/assets/descriptor-input.bin": b"fd123"}
    if (read_archive(archive.read_bytes()) != expected or
            selector.read_bytes() != b"DUNIT-PRIVATE-STATIC-APP-1\n/app/descriptor_scope\n/assets/descriptor-input.bin\n"):
        raise RuntimeError("actual descriptor archive or selector differs from its checked inputs")
    check(expected["/app/descriptor_scope"], architecture="aarch64")
    for filename in ("expected-stdout.txt", "expected-stderr.txt", "selector.txt", "markers.json"):
        shutil.copyfile(job / filename, evidence / ("descriptor-" + filename))
    exact = ("[Green Tea] DUNITRD1 archive validated; files=2", "[Green Tea] AArch64 archive ELF map/copy/permissions/destroy: images=1")
    return job, archive, selector, exact, sum(map(len, expected.values())), {
        "archive_sha256": digest(archive), "selector_sha256": digest(selector), "elf_sha256": digest(elf), "files": 2}


def source_state(root: Path) -> dict:
    # A standalone source snapshot need not carry .git; never mislabel such a
    # local run as a clean commit. CI checkout records its exact commit/dirty bit.
    result = {"commit": None, "dirty": None}
    probe = subprocess.run(["git", "rev-parse", "--show-toplevel"], cwd=root,
                           text=True, capture_output=True)
    if probe.returncode == 0 and Path(probe.stdout.strip()).resolve() == root:
        result = {"commit": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip(),
                  "dirty": bool(subprocess.check_output(["git", "status", "--porcelain"], cwd=root))}
    files = set()
    for directory in (root / "kernel/src", root / "hal/arch/aarch64", root / "userspace/libdunit/src", root / "abi"):
        files.update(p for p in directory.rglob("*") if p.is_file() and not p.is_symlink()
                     and not {"target", ".git", "__pycache__"} & set(p.relative_to(root).parts))
    for fixture in ALL_FIXTURES:
        files.update(p for p in fixture.manifest(root).parent.rglob("*")
                     if p.is_file() and not p.is_symlink() and "target" not in p.relative_to(root).parts)
    for program in load_profile("minimal", "aarch64")["apps"]:
        files.update(p for p in (root / "userspace/system_apps" / program).rglob("*") if p.is_file() and not p.is_symlink() and "target" not in p.relative_to(root).parts)
    files.update(root / name for name in ("kernel/Cargo.toml", "kernel/Cargo.lock", "kernel/linker.ld",
                 "kernel/.cargo/config.toml", "userspace/libdunit/Cargo.toml", "tools/arm64_el0_evidence.py",
                 "tools/fixtures/arm64_static_app/make_job.py", "tools/fixtures/arm64_fsck_app/make_job.py", "tools/fixtures/arm64_descriptor_scope/make_job.py", "tools/arm64_sleep_markers.json", "tools/arm64_task_registry_markers.json", "tools/install_disk.py", "tools/arm64_switch_markers.json", "images/minimal/profile.json", "userspace/minimal-aarch64.mk",
                 "tools/arm64_el0_probe_image.py", "tools/arm64_boot_markers.json", "tools/arm64_clock_service_markers.json",
                 "tools/arm64_read_service_markers.json", "tools/arm64_write_service_markers.json", "tools/arm64_file_meta_markers.json", "tools/arm64_el0_vm_fault_markers.json",
                 "tools/check_image_profile.py", "tools/pack_initrd.py",
                 "tools/test_arm64_el0_evidence.py", "tools/test_dual_arch_smoke.py", "tools/gen_abi.py",
                 "tools/test_scheduler_queue.py", "tools/test_runnable_queue_host.rs", "tools/test_scheduler_host.rs",
                 "tools/qemu_test.py", "tools/dual_arch_smoke.py", "tools/check_userspace_elf.py",
                 "tools/check_kernel_elf.py", "tools/boot_image_validation.py", "tools/check_arm_wait_proof.py"))
    result["inputs_sha256"] = {str(p.relative_to(root)): digest(p) for p in sorted(files)}
    return result


def zip_evidence(evidence: Path, destination: Path) -> None:
    with zipfile.ZipFile(destination, "x", compression=zipfile.ZIP_DEFLATED) as archive:
        for path in sorted(evidence.rglob("*")):
            if path.is_file():
                archive.write(path, path.relative_to(evidence))


def run(root: Path, out: Path) -> None:
    out = out.resolve()
    if not out.is_relative_to(root / "build") or out == root / "build":
        raise ValueError("evidence output must be a new directory below build/")
    out.mkdir(parents=True, exist_ok=False)
    evidence = out / "evidence"
    evidence.mkdir()
    metadata = {"purpose": "private ARM EL0 execution evidence, not release or general ARM task support",
                "status": "incomplete", "cases": {}}
    provenance = evidence / "provenance.json"
    def save():
        provenance.write_text(json.dumps(metadata, indent=2, sort_keys=True) + "\n")
    try:
        metadata["source"] = source_state(root)
        save()
        for tool in ("gen_abi.py", "test_arm64_el0_evidence.py", "test_dual_arch_smoke.py", "test_scheduler_queue.py", "test_arm_lazy_fault.py"):
            args = ["--check"] if tool == "gen_abi.py" else []
            run_logged([sys.executable, str(root / "tools" / tool), *args], root,
                       evidence / f"host-{tool}.log")
        run_logged(["rustc", "--edition=2021", "--test", str(root / "tools/test_task_identity_host.rs"), "-o", str(out / "task-identity-host")], root, evidence / "host-task-identity-build.log")
        run_logged([str(out / "task-identity-host")], root, evidence / "host-task-identity.log")
        run_logged(["rustc", "--edition=2021", "--test", str(root / "tools/test_arm_switch_host.rs"), "-o", str(out / "arm-switch-host")], root, evidence / "host-arm-switch-build.log")
        run_logged([str(out / "arm-switch-host")], root, evidence / "host-arm-switch.log")
        prepare_limine(root)
        metadata["limine"] = {"commit": LIMINE_COMMIT, "inputs": LIMINE_HASHES}
        metadata["firmware_sha256"] = [digest(p) for p in resolve_aavmf()]
        metadata["toolchain"] = {tool: subprocess.check_output(command, text=True).strip()
                                 for tool, command in (("rustc", ["rustc", "-Vv"]),
                                                       ("cargo", ["cargo", "-V"]),
                                                       ("ld.lld", ["ld.lld", "--version"]),
                                                       ("qemu", ["qemu-system-aarch64", "--version"]))}
        kernels, metadata["kernels"] = {}, {}
        for enabled in (False, True):
            name = "private" if enabled else "default"
            kernels[name], metadata["kernels"][name] = build_kernel(root, out, evidence, enabled)
            save()
        if digest(kernels["default"]) == digest(kernels["private"]):
            raise RuntimeError("default and feature kernels must be distinct")
        fixtures, metadata["fixtures"] = build_fixtures(root, out, evidence)
        archive, metadata["root_archive"] = build_root_archive(root, out, evidence)
        images, metadata["images"] = {}, {}
        for name in kernels:
            images[name], metadata["images"][name] = build_media(root, out, evidence, kernels[name], fixtures, archive, name)
            save()
        # Every actual ESP member besides the kernel must be byte-identical.
        default = metadata["images"]["default"]["readback"]
        private = metadata["images"]["private"]["readback"]
        if {k: v for k, v in default.items() if k != "/boot/kernel.elf"} != \
                {k: v for k, v in private.items() if k != "/boot/kernel.elf"}:
            raise RuntimeError("default and private module bytes differ")
        for enabled in (False, True):
            name = "private" if enabled else "default"
            for gic in (2, 3):
                metadata["cases"][f"{name}-gicv{gic}"] = boot_case(root, out, evidence, images[name], enabled, gic)
                save()
        # Actual unchanged Minimal package app needs a different root archive
        # from the single-file scoped Read/FileMeta fixture. Both complete
        # sets get identical default/private media, without relaxing either.
        job, static_archive, selector, static_exact, payload_bytes, app_count, metadata["static_job"] = build_static_job(root, out, evidence)
        static_images, metadata["static_images"] = {}, {}
        for name in kernels:
            static_images[name], metadata["static_images"][name] = build_media(root, out, evidence, kernels[name], fixtures, static_archive, "static-" + name, selected=STATIC_SELECTED, selector=selector)
            save()
        static_default = metadata["static_images"]["default"]["readback"]
        static_private = metadata["static_images"]["private"]["readback"]
        if {k:v for k,v in static_default.items() if k != "/boot/kernel.elf"} != {k:v for k,v in static_private.items() if k != "/boot/kernel.elf"}:
            raise RuntimeError("static default and private module bytes differ")
        for enabled in (False, True):
            name = "private" if enabled else "default"
            for gic in (2, 3):
                spec = static_marker_spec(root, job, enabled, gic, static_exact, payload_bytes, app_count)
                metadata["cases"][f"static-{name}-gicv{gic}"] = boot_case(root, out, evidence, static_images[name], enabled, gic, prefix="static-", spec=spec, archive_exact=static_exact, queue_exact=STATIC_QUEUE_EXACT)
                save()
        # Actual unchanged fsck SDK binary reads true installer-formatted
        # disposable snapshots, independently checking four V2/V3 verdicts.
        # Default kernel gets identical stable data and must not execute it.
        metadata["fsck_jobs"] = {}
        for version, variant, gic in FSCK_CASES:
            name, job, fs_archive, fs_selector, volume, exact, size, count, record = build_fsck_job(root, out, evidence, version, variant)
            fs_images, record["images"] = {}, {}
            fs_images["private"], record["images"]["private"] = build_media(root, out, evidence, kernels["private"], fixtures, fs_archive, name+"-private", selected=FSCK_SELECTED, selector=fs_selector, volume=volume)
            spec = static_marker_spec(root, job, True, gic, exact, size, count, switches=False)
            metadata["cases"][f"{name}-private-gicv{gic}"] = boot_case(root, out, evidence, fs_images["private"], True, gic, prefix=name+"-", spec=spec, archive_exact=exact, queue_exact=STATIC_QUEUE_EXACT)
            if version == 3 and variant == "clean":
                fs_images["default"], record["images"]["default"] = build_media(root, out, evidence, kernels["default"], fixtures, fs_archive, name+"-default", selected=FSCK_SELECTED, selector=fs_selector, volume=volume)
                if {k:v for k,v in record["images"]["default"]["readback"].items() if k != "/boot/kernel.elf"} != {k:v for k,v in record["images"]["private"]["readback"].items() if k != "/boot/kernel.elf"}:
                    raise RuntimeError("fsck default and private module bytes differ")
                spec = static_marker_spec(root, job, False, gic, exact, size, count, switches=False)
                metadata["cases"][f"{name}-default-gicv{gic}"] = boot_case(root, out, evidence, fs_images["default"], False, gic, prefix=name+"-", spec=spec, archive_exact=exact, queue_exact=STATIC_QUEUE_EXACT)
            if digest(volume) != record["volume_sha256"]:
                raise RuntimeError("read-only DunitFS snapshot changed")
            record["unchanged_after_guest"] = True
            metadata["fsck_jobs"][name] = record
            save()
        # Exact descriptor app uses a different two-entry owned root. Its
        # expected independent stdout/stderr are nonempty and scope-specific.
        job, desc_archive, desc_selector, desc_exact, desc_payload, metadata["descriptor_job"] = build_descriptor_job(root, out, evidence, fixtures["descriptor_scope"])
        desc_images, metadata["descriptor_job"]["images"] = {}, {}
        for name in kernels:
            desc_images[name], metadata["descriptor_job"]["images"][name] = build_media(root, out, evidence, kernels[name], fixtures, desc_archive, "descriptor-"+name, selected=FSCK_SELECTED, selector=desc_selector)
        d0 = metadata["descriptor_job"]["images"]["default"]["readback"]
        d1 = metadata["descriptor_job"]["images"]["private"]["readback"]
        if {k:v for k,v in d0.items() if k != "/boot/kernel.elf"} != {k:v for k,v in d1.items() if k != "/boot/kernel.elf"}:
            raise RuntimeError("descriptor default/private bytes differ")
        for enabled, gic in ((False,2), (True,2), (True,3)):
            name = "private" if enabled else "default"
            spec = static_marker_spec(root, job, enabled, gic, desc_exact, desc_payload, 1, switches=False)
            if enabled and "[ARM-APP-CAPTURE] stderr bytes=15 hex=736570617261746520737464657272" not in spec["required"]:
                raise RuntimeError("descriptor test did not require exact separate stderr")
            metadata["cases"][f"descriptor-{name}-gicv{gic}"] = boot_case(root, out, evidence, desc_images[name], enabled, gic, prefix="descriptor-", spec=spec, archive_exact=desc_exact, queue_exact=STATIC_QUEUE_EXACT)
            save()
        metadata["status"] = "passed"
    finally:
        save()
        zip_evidence(evidence, out / "arm64-el0-private-evidence.zip")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out-dir", type=Path, default=ROOT / "build/arm64-el0-evidence")
    args = parser.parse_args()
    run(ROOT, args.out_dir)


if __name__ == "__main__":
    main()
