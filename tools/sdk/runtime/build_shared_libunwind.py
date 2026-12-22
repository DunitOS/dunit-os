#!/usr/bin/env python3
"""Build a native shared libunwind DSO and a Dunit PIE cross-DSO fixture."""

import argparse
import json
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile

from build_compiler_rt import llvm_programs
from build_libunwind import HEADERS, REGISTER_OBJECTS, ROOT, SOURCE_ROOT, SOURCE_SHA256, SOURCE_VERSION
from build_libunwind import configure_upstream, extract_source, sdk, symbols


FIXTURE = ROOT / "tests/fixtures/cpp20-unwind-shared"
UNWIND = "libunwind.so.1"
BRIDGE = "libdunit_unwind_bridge.so.1"


def shared_objects(build, sysroot):
    commands = json.loads((build / "compile_commands.json").read_text())
    selected = [cmd for cmd in commands if "unwind_shared_objects.dir" in cmd.get("output", "")]
    required = {f"--sysroot={sysroot}", "--no-default-config", "-nostdinc", "-fPIC", "-march=x86-64"}
    sources = {Path(cmd["file"]).name for cmd in selected}
    if not REGISTER_OBJECTS <= sources:
        raise ValueError("the upstream DSO omitted native register assembly")
    outputs = []
    for item in selected:
        args = shlex.split(item["command"])
        target = (f"--target={sdk.TARGET}" in args or
                  any(args[i + 1] == sdk.TARGET for i, arg in enumerate(args[:-1]) if arg == "-target"))
        file = (build / item["output"]).resolve()
        if not target or not required <= set(args) or not file.is_relative_to(build):
            raise ValueError(f"invalid native PIC compile command for {item['file']}")
        outputs.append(file)
    return outputs


def dynamic_contract(info, interp, soname, needed):
    actual_interp = re.findall(r"Requesting program interpreter: ([^\]]+)", info)
    actual_soname = re.findall(r"\(SONAME\).*?\[([^\]]+)\]", info)
    actual_needed = re.findall(r"\(NEEDED\).*?\[([^\]]+)\]", info)
    if (actual_interp != ([interp] if interp else []) or actual_soname != ([soname] if soname else [])
            or actual_needed != list(needed)):
        raise ValueError("unexpected native interpreter, SONAME or NEEDED")
    if (len(re.findall(r"^\s+GNU_EH_FRAME\s", info, re.MULTILINE)) != 1
            or len(re.findall(r"^\s+GNU_RELRO\s", info, re.MULTILINE)) != 1
            or not re.search(r"\(FLAGS\).*?\bBIND_NOW\b", info)
            or re.search(r"\((?:RPATH|RUNPATH|TEXTREL)\)|\(FLAGS\).*?\bTEXTREL\b", info)):
        raise ValueError("expected indexed DWARF, RELRO, NOW and no embedded search path or text relocations")


def check_dynamic(file, env, *, interp=None, soname=None, needed=()):
    sdk.require_profile_image(file, True)
    subprocess.run([sys.executable, ROOT / "tools/check_userspace_elf.py", "--allow-dynamic", file],
                   env=env, check=True)
    info = subprocess.check_output(["readelf", "--wide", "-h", "-l", "-d", file], env=env, text=True)
    dynamic_contract(info, interp, soname, needed)


def link_shared(lld, sysroot, env, output, objects, *, musl):
    # Keep the native SDK's ELF security flags; replace the executable-only
    # tail with a DSO link and an explicit guest SONAME.
    link = sdk.link_command(lld, sysroot, True, False)
    link = link[:link.index("-pie")]
    inputs = ["crti.o", *objects, "libc.so", "crtn.o"] if musl else objects
    subprocess.run([*link, "--eh-frame-hdr", "-shared", "-soname", output.name, "-o", output, *inputs],
                   cwd=sysroot / "lib", env=env, check=True)
    check_dynamic(output, env, soname=output.name, needed=("libc.so",) if musl else ())


def build_smoke(package, scratch, sysroot, llvm_bin, tools, lld, env):
    profile = sdk.emit_profile(sysroot, scratch / "profiles", "pie")
    obj, bridge_obj = scratch / "smoke.o", scratch / "bridge.o"
    sdk.profile_step(profile, llvm_bin, [FIXTURE / "backtrace.cpp"], obj,
                     compile_only=True, trace=True,
                     compile_flags=["-D_GNU_SOURCE", "-I", str(package / "include"),
                                    "-fasynchronous-unwind-tables", "-fomit-frame-pointer"])
    if not {"_Unwind_Backtrace", "dunit_shared_unwind_bridge"} <= symbols(
            tools["llvm-nm"], obj, env, undefined=True):
        raise ValueError("the fixture must import actual runtime and bridge symbols")
    subprocess.run([tools["clang"], "--no-default-config", f"--target={sdk.TARGET}", "-fPIC",
                    "-c", FIXTURE / "bridge.S", "-o", bridge_obj], env=env, check=True)
    sdk.require_elf(bridge_obj, 1)
    libdir = package / "overlay/system/lib"
    libdir.mkdir(parents=True)
    unwind = libdir / UNWIND
    shutil.copyfile(package / "lib" / UNWIND, unwind)
    bridge = libdir / BRIDGE
    link_shared(lld, sysroot, env, bridge, [bridge_obj], musl=False)
    exe = package / "overlay/app/cpp20_unwind_shared"
    exe.parent.mkdir(parents=True)
    start, libc = sdk.startup(True)
    link = sdk.link_command(lld, sysroot, True, True)
    subprocess.run([*link, "--eh-frame-hdr", "-o", exe, start, "crti.o", obj,
                    bridge, unwind, libc, "crtn.o"], cwd=sysroot / "lib", env=env, check=True)
    check_dynamic(exe, env, interp=sdk.INTERPRETER, needed=(BRIDGE, UNWIND, "libc.so"))
    return exe, bridge


def build(source, sysroot, llvm_bin, output, jobs):
    if output.is_symlink() or output.exists():
        raise ValueError(f"output directory already exists: {output}")
    sysroot = sysroot.resolve(strict=True)
    llvm_bin = llvm_bin.resolve(strict=True)
    output = output.resolve()
    sdk_root = sysroot.parent
    if output.is_relative_to(sysroot) or (
            (sdk_root / "sdk-manifest.json").is_file() and output.is_relative_to(sdk_root)):
        raise ValueError("shared libunwind output must be outside the sysroot and sealed SDK")
    inputs = sdk.sysroot_inputs(sysroot, pie=True)
    env = sdk.safe_environment()
    env["LC_ALL"] = "C"
    for name in ("CC", "CXX", "ASM", "CFLAGS", "CPPFLAGS", "CXXFLAGS", "ASMFLAGS",
                 "LDFLAGS", "CMAKE_TOOLCHAIN_FILE", "CMAKE_GENERATOR", "CMAKE_PREFIX_PATH"):
        env.pop(name, None)
    tools = llvm_programs(llvm_bin, env)
    _, lld = sdk.llvm_tools(llvm_bin, env, exact_token=True)
    with tempfile.TemporaryDirectory(prefix=".dunit-unwind-shared-", dir=output.parent) as temp:
        scratch = Path(temp)
        tree = extract_source(source, scratch)
        configured = configure_upstream(tree, scratch, sysroot, tools, env, shared=True)
        objects = shared_objects(configured, sysroot)
        subprocess.run(["cmake", "--build", configured, "--target", "unwind_shared_objects",
                        "--parallel", str(jobs)], env=env, check=True)
        for obj in objects:
            sdk.require_elf(obj, 1)
        package = scratch / "package"
        (package / "lib").mkdir(parents=True)
        unwind = package / "lib" / UNWIND
        link_shared(lld, sysroot, env, unwind, objects, musl=True)
        upstream = tree / "libunwind"
        (package / "include").mkdir()
        for header in HEADERS:
            shutil.copyfile(upstream / "include" / header, package / "include" / header)
        shutil.copyfile(upstream / "LICENSE.TXT", package / "LICENSE.TXT")
        executable, bridge = build_smoke(package, scratch, sysroot, llvm_bin, tools, lld, env)
        metadata = {
            "target": sdk.TARGET, "llvm_version": SOURCE_VERSION, "source_sha256": SOURCE_SHA256,
            "sysroot_inputs": inputs, "soname": UNWIND, "unwind_sha256": sdk.digest(unwind),
            "smoke_sha256": sdk.digest(executable), "bridge_sha256": sdk.digest(bridge),
            "pic_objects": len(objects), "profile": "native dynamic libunwind cross-DSO DWARF backtrace",
        }
        (package / "build.json").write_text(json.dumps(metadata, indent=2, sort_keys=True) + "\n")
        package.rename(output)
    print(f"[LIBUNWIND-DSO] {output / 'lib' / UNWIND} sha256={metadata['unwind_sha256']}")
    print(f"[LIBUNWIND-DSO] {output / 'overlay'} smoke sha256={metadata['smoke_sha256']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-archive", required=True, type=Path,
                        help=f"official {SOURCE_ROOT}.tar.xz release asset")
    parser.add_argument("--sysroot", required=True, type=Path, help="prepared Dunit musl sysroot")
    parser.add_argument("--llvm-bin", required=True, type=Path, help="official pinned LLVM bin directory")
    parser.add_argument("--output", required=True, type=Path, help="new directory for shared package and overlay")
    parser.add_argument("--jobs", type=int, default=4)
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    try:
        build(args.source_archive, args.sysroot, args.llvm_bin, args.output, args.jobs)
    except (OSError, ValueError, tarfile.TarError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
