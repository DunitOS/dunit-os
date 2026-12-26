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
        return f"dunit-el0-{self.slot}"

    def manifest(self, root: Path) -> Path:
        return root / "tools/fixtures" / self.crate / "Cargo.toml"


FIXTURES = (
    Fixture("probe", "arm64_native_call", "arm64_native_call"),
    Fixture("fault", "arm64_el0_guard", "arm64_el0_fault"),
    Fixture("timeout", "arm64_el0_guard", "arm64_el0_timeout"),
    Fixture("stack", "arm64_el0_stack", "arm64_el0_stack"),
    Fixture("clock", "arm64_clock_service", "arm64_clock_service"),
    Fixture("read", "arm64_read_service", "arm64_read_service"),
    Fixture("write", "arm64_write_service", "arm64_write_service"),
)
PRIVATE_SYMBOLS = {"green_tea_arm_enter_el0", "GREEN_TEA_ARM_ACTIVE"}
EL0_FORBIDDEN = ("[Green Tea] ARM EL0", "[ARM-EL0-FAIL]")
PRIVATE_QUEUE_PREFIX = "[Green Tea] ARM EL0 common runnable queue:"
# Seven external fixture ELFs and one intentional repeat of the SVC fixture.
# Generic queue markers cannot qualify an omitted or duplicated job.
PRIVATE_QUEUE_EXACT = (PRIVATE_QUEUE_PREFIX + " 8 external fixtures; FIFO, stale generation rejected, retired; no scheduler")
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
    "[ARM-VFS] independent cursors, read_at, retained/pinned descriptions, failed mutation+no leaks; bounded ELF files=0 PASS")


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
    for fixture in FIXTURES:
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


def verify_config(config: bytes) -> None:
    lines = config.decode("utf-8").splitlines()
    # Audit exact label/path pairing and the normal kernel path, independent of
    # the packer. An extra or substituted module must never count as proof.
    expected = ["timeout: 0", "/Green Tea EL0 private fixture", "    protocol: limine",
                "    path: boot():/boot/kernel.elf"]
    for fixture in FIXTURES:
        expected += [f"    module_path: boot():/boot/{fixture.slot}.elf", f"    module_cmdline: {fixture.label}"]
        if fixture.slot == "read":
            # The existing packer places the read-only root archive before
            # the optional unmounted MemFS Write fixture. Audit that order.
            expected += ["    module_path: boot():/boot/root-archive.bin", "    module_cmdline: dunit-root-archive"]
    if lines != expected:
        raise RuntimeError("unexpected private module config")


def build_media(root: Path, out: Path, evidence: Path, kernel: Path,
                fixtures: dict[str, Path], archive: Path, name: str) -> tuple[Path, dict]:
    loader = root / "limine/BOOTAA64.EFI"
    check_efi(loader.read_bytes(), "aarch64")
    directory = out / f"media-{name}"
    run_logged([sys.executable, str(root / "tools/arm64_el0_probe_image.py"), "--out-dir", str(directory),
                "--loader", str(loader), "--kernel", str(kernel)] +
               [arg for fixture in FIXTURES for arg in (f"--{fixture.slot}", str(fixtures[fixture.slot]))] +
               ["--archive", str(archive)],
               root, evidence / f"pack-{name}.log")
    image = directory / "arm64-el0-probe.img"
    expected = {"/EFI/BOOT/BOOTAA64.EFI": loader, "/boot/kernel.elf": kernel,
                "/boot/root-archive.bin": archive}
    expected.update({f"/boot/{slot}.elf": path for slot, path in fixtures.items()})
    readback = {}
    with tempfile.TemporaryDirectory(dir=directory) as tmp:
        scratch = Path(tmp)
        for index, (member, source) in enumerate(expected.items()):
            copied = scratch / str(index)
            if extract_fat(image, "::" + member, copied) != source.read_bytes():
                raise RuntimeError(f"{name} ESP actual bytes differ: {member}")
            readback[member] = digest(copied)
        config = scratch / "limine.conf"
        verify_config(extract_fat(image, "::/limine.conf", config))
        readback["/limine.conf"] = digest(config)
        shutil.copyfile(config, evidence / f"{name}-limine.conf")
    return image, {"sha256": digest(image), "readback": readback}


def marker_spec(root: Path, enabled: bool, gic: int) -> dict:
    boot = json.loads((root / "tools/arm64_boot_markers.json").read_text())
    private = json.loads((root / "tools/arm64_write_service_markers.json").read_text())
    required = boot["required"] + [f"[Green Tea] ARM IRQ armed: GICv{gic}", *ARCHIVE_REQUIRED]
    forbidden = boot["forbidden"] + private["forbidden"] + ["[Green Tea] no ARM archive; bootstrap only"]
    if enabled:
        if PRIVATE_QUEUE_EXACT not in private["required"]:
            raise RuntimeError("Write fixture marker set does not require the exact eight-job runnable queue")
        required += private["required"]
        ready = private["run"]["ready_marker"]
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


def verify_result(report: dict, image: Path, serial: str, spec: dict) -> None:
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
    if not set(ARCHIVE_EXACT) <= set(lines):
        raise RuntimeError("actual ARM root/ELF manifest counts must match exactly")
    queue_lines = [line for line in lines if line.startswith(PRIVATE_QUEUE_PREFIX)]
    expected_queue = [PRIVATE_QUEUE_EXACT] if PRIVATE_QUEUE_EXACT in spec["required"] else []
    if queue_lines != expected_queue:
        raise RuntimeError("private runnable queue must report exactly eight jobs once; default must report none")


def boot_case(root: Path, out: Path, evidence: Path, image: Path,
              enabled: bool, gic: int) -> dict:
    name = f"{'private' if enabled else 'default'}-gicv{gic}"
    case = evidence / name
    case.mkdir()
    workdir = out / "work" / name
    workdir.parent.mkdir(exist_ok=True)
    markers = case / "markers.json"
    spec = marker_spec(root, enabled, gic)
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
    verify_result(report, image, (case / "qemu-serial.full.log").read_text(), spec)
    if digest(image) != original:
        raise RuntimeError(f"{name}: ESP bytes changed")
    print(f"[ARM-EL0-EVIDENCE] {name} PASS {original}", flush=True)
    return {"image_sha256": original, "gic": gic, "private_feature": enabled,
            "result_sha256": digest(case / "result.json"), "serial_sha256": digest(case / "qemu-serial.full.log")}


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
    for fixture in FIXTURES:
        files.update(p for p in fixture.manifest(root).parent.rglob("*")
                     if p.is_file() and not p.is_symlink() and "target" not in p.relative_to(root).parts)
    files.update(root / name for name in ("kernel/Cargo.toml", "kernel/Cargo.lock", "kernel/linker.ld",
                 "kernel/.cargo/config.toml", "userspace/libdunit/Cargo.toml", "tools/arm64_el0_evidence.py",
                 "tools/arm64_el0_probe_image.py", "tools/arm64_boot_markers.json", "tools/arm64_clock_service_markers.json",
                 "tools/arm64_read_service_markers.json", "tools/arm64_write_service_markers.json",
                 "tools/check_image_profile.py", "tools/pack_initrd.py",
                 "tools/test_arm64_el0_evidence.py", "tools/test_dual_arch_smoke.py", "tools/gen_abi.py",
                 "tools/test_scheduler_queue.py", "tools/test_runnable_queue_host.rs", "tools/test_scheduler_host.rs",
                 "tools/qemu_test.py", "tools/dual_arch_smoke.py", "tools/check_userspace_elf.py",
                 "tools/check_kernel_elf.py", "tools/boot_image_validation.py"))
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
        for tool in ("gen_abi.py", "test_arm64_el0_evidence.py", "test_dual_arch_smoke.py", "test_scheduler_queue.py"):
            args = ["--check"] if tool == "gen_abi.py" else []
            run_logged([sys.executable, str(root / "tools" / tool), *args], root,
                       evidence / f"host-{tool}.log")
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
