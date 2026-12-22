#!/usr/bin/env python3
"""Build a static LLVM libunwind package and native DWARF walk fixture."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import dunit_cxx as sdk


ROOT = Path(__file__).resolve().parents[3]
FIXTURE = ROOT / "tests/fixtures/cpp20-unwind"
SOURCE_VERSION = "23.1.5"
SOURCE_SHA256 = "fb50b1eac93ddeb3aa8dab4cfe324dff74f4a9c2bdee6160c9e36188f8d06a6e"
SOURCE_ROOT = f"llvm-project-{SOURCE_VERSION}.src"
SOURCE_TREES = ("libunwind", "cmake", "runtimes/cmake")
HEADERS = ("__libunwind_config.h", "libunwind.h", "unwind.h",
           "unwind_arm_ehabi.h", "unwind_itanium.h")
SYMBOLS = {"_Unwind_Backtrace", "_Unwind_GetIP", "dl_iterate_phdr", "__unw_getcontext"}
REGISTER_OBJECTS = {"UnwindRegistersRestore.S", "UnwindRegistersSave.S"}


def extract_source(archive, directory):
    with archive.open("rb") as stream:
        actual = hashlib.file_digest(stream, "sha256").hexdigest()
        if actual != SOURCE_SHA256:
            raise ValueError(f"LLVM source SHA-256 mismatch: got {actual}, need {SOURCE_SHA256}")
        stream.seek(0)
        prefixes = tuple(f"{SOURCE_ROOT}/{tree}/" for tree in SOURCE_TREES)
        with tarfile.open(fileobj=stream, mode="r|xz") as sources:
            members = (member for member in sources if member.name.startswith(prefixes))
            sources.extractall(directory, members=members, filter="data")
    return directory / SOURCE_ROOT


def audit_compiles(path, sysroot):
    commands = json.loads(path.read_text())
    for item in commands:
        args = shlex.split(item["command"])
        target = (f"--target={sdk.TARGET}" in args or
                  any(args[i + 1] == sdk.TARGET for i, arg in enumerate(args[:-1]) if arg == "-target"))
        allowed = {f"--sysroot={sysroot}", "--no-default-config", "-nostdinc", "-march=x86-64"}
        if not target or not allowed <= set(args):
            raise ValueError(f"invalid target compile command for {item['file']}")
    sources = {Path(item["file"]).name for item in commands}
    if not REGISTER_OBJECTS <= sources:
        raise ValueError("the upstream archive build omitted native register assembly")
    return len(commands)


def symbols(nm, file, env, *, undefined=False):
    mode = "--undefined-only" if undefined else "--defined-only"
    output = subprocess.check_output([nm, mode, "--format=posix", file], env=env, text=True)
    return {parts[0] for line in output.splitlines() if (parts := line.split()) and len(parts) >= 2}


def configure_upstream(tree, scratch, sysroot, tools, env, *, shared=False):
    # The monorepo's libunwind subproject expects ASM to be enabled by its
    # parent; configuring it directly silently leaves out register save/restore.
    wrapper = scratch / "configure"
    wrapper.mkdir()
    lines = ["cmake_minimum_required(VERSION 3.20)", "project(DunitUnwind LANGUAGES C CXX ASM)"]
    if shared:
        # Teach Generic CMake to generate the upstream PIC object target.
        # Only Dunit's explicit ELF linker creates the shipped DSO.
        lines.append("set_property(GLOBAL PROPERTY TARGET_SUPPORTS_SHARED_LIBS TRUE)")
    lines.append('add_subdirectory("${LLVM_SOURCE_ROOT}/libunwind" upstream)')
    (wrapper / "CMakeLists.txt").write_text("\n".join(lines) + "\n")
    flags = ("--no-default-config", "-march=x86-64", "-nostdinc",
             "-isystem", str(sysroot / "include"),
             f"-ffile-prefix-map={scratch}=/dunit/libunwind-build",
             f"-ffile-prefix-map={sysroot}=/dunit/sysroot")
    if shared:
        flags = (*flags, "-fPIC")
    ordinary = shlex.join((*flags, "-D_GNU_SOURCE", "-fno-stack-protector", "-fasynchronous-unwind-tables"))
    config = {
        "LLVM_SOURCE_ROOT": tree,
        "CMAKE_BUILD_TYPE": "Release",
        "CMAKE_SYSTEM_NAME": "Generic",
        "CMAKE_SYSTEM_PROCESSOR": "x86_64",
        "CMAKE_SYSROOT": sysroot,
        "CMAKE_C_COMPILER": tools["clang"],
        "CMAKE_CXX_COMPILER": tools["clang++"],
        "CMAKE_ASM_COMPILER": tools["clang"],
        "CMAKE_AR": tools["llvm-ar"],
        "CMAKE_RANLIB": tools["llvm-ranlib"],
        "CMAKE_C_COMPILER_TARGET": sdk.TARGET,
        "CMAKE_CXX_COMPILER_TARGET": sdk.TARGET,
        "CMAKE_ASM_COMPILER_TARGET": sdk.TARGET,
        "CMAKE_C_FLAGS": ordinary,
        "CMAKE_CXX_FLAGS": ordinary,
        "CMAKE_ASM_FLAGS": shlex.join(flags),
        "CMAKE_TRY_COMPILE_TARGET_TYPE": "STATIC_LIBRARY",
        "CMAKE_EXPORT_COMPILE_COMMANDS": "ON",
        "LIBUNWIND_ENABLE_STATIC": "OFF" if shared else "ON",
        "LIBUNWIND_ENABLE_SHARED": "ON" if shared else "OFF",
        "LIBUNWIND_ENABLE_THREADS": "ON",
        "LIBUNWIND_USE_COMPILER_RT": "ON",
        "LIBUNWIND_USE_FRAME_HEADER_CACHE": "OFF",
        "LIBUNWIND_INCLUDE_TESTS": "OFF",
        "LIBUNWIND_INCLUDE_DOCS": "OFF",
        # Dunit musl defines these interfaces in libc. Do not have compile-only
        # library probes add ELF dependent-library records for split libraries.
        "LIBUNWIND_HAS_DL_LIB": "OFF",
        "LIBUNWIND_HAS_PTHREAD_LIB": "OFF",
    }
    build = scratch / "build"
    subprocess.run(["cmake", "-S", wrapper, "-B", build, "-G", "Ninja",
                    *(f"-D{key}={value}" for key, value in config.items())], env=env, check=True)
    return build


def build_archive(tree, scratch, sysroot, tools, env, jobs):
    build = configure_upstream(tree, scratch, sysroot, tools, env)
    count = audit_compiles(build / "compile_commands.json", sysroot)
    subprocess.run(["cmake", "--build", build, "--target", "unwind_static",
                    "--parallel", str(jobs)], env=env, check=True)
    archive = build / "lib/libunwind.a"
    sdk.require_archive(archive)
    if not (SYMBOLS - {"dl_iterate_phdr"}) <= symbols(tools["llvm-nm"], archive, env):
        raise ValueError("native libunwind archive is missing required code")
    if "dl_iterate_phdr" not in symbols(tools["llvm-nm"], archive, env, undefined=True):
        raise ValueError("libunwind must find ELF unwind sections through target musl")
    return archive, count


def build_smoke(package, scratch, sysroot, llvm_bin, tools, env):
    profile = sdk.emit_profile(sysroot, scratch / "profiles", "static")
    clang, lld = tools["clang"], tools["ld.lld"]
    obj, bridge = (scratch / name for name in ("smoke.o", "bridge.o"))
    sdk.profile_step(profile, llvm_bin, [FIXTURE / "backtrace.cpp"], obj,
                     compile_only=True, trace=True,
                     compile_flags=["-D_GNU_SOURCE", "-isystem", str(package / "include"),
                                    "-fasynchronous-unwind-tables", "-fomit-frame-pointer"])
    if "_Unwind_Backtrace" not in symbols(tools["llvm-nm"], obj, env, undefined=True):
        raise ValueError("C++ fixture did not import the upstream backtrace API")
    subprocess.run([clang, "--no-default-config", f"--target={sdk.TARGET}", "-c",
                    FIXTURE / "bridge.S", "-o", bridge], env=env, check=True)
    sdk.require_elf(bridge, 1)
    binary = package / "overlay/app/cpp20_unwind_static"
    binary.parent.mkdir(parents=True)
    name = package / "lib/libunwind.a"
    start, libc = sdk.startup(False)
    link = sdk.link_command(lld, sysroot, False, True)
    # musl's dl_iterate_phdr exposes this ELF program header to libunwind.
    linked = subprocess.check_output([*link, "--eh-frame-hdr", "-o", binary,
                                      start, "crti.o", obj, bridge, name, libc, "crtn.o"],
                                     cwd=sysroot / "lib", env=env, text=True)
    if f"{name}(UnwindLevel1-gcc-ext.c.obj)" not in linked:
        raise ValueError("backtrace must link from the packaged upstream archive")
    sdk.require_profile_image(binary, False)
    subprocess.run([sys.executable, ROOT / "tools/check_userspace_elf.py", binary], env=env, check=True)
    headers = subprocess.check_output(["readelf", "--wide", "--program-headers", binary],
                                      env=env, text=True)
    if len(re.findall(r"^\s+GNU_EH_FRAME\s", headers, re.MULTILINE)) != 1:
        raise ValueError("the executable must map exactly one GNU unwind header")
    if not SYMBOLS <= symbols(tools["llvm-nm"], binary, env):
        raise ValueError("the executable must contain LLVM unwinding and Dunit musl support")
    return binary


def build(source, sysroot, llvm_bin, output, jobs):
    if sdk.LLVM_VERSION != SOURCE_VERSION:
        raise ValueError("the libunwind source pin no longer matches the SDK LLVM version")
    if output.is_symlink() or output.exists():
        raise ValueError(f"output directory already exists: {output}")
    sysroot = sysroot.resolve(strict=True)
    llvm_bin = llvm_bin.resolve(strict=True)
    output = output.resolve()
    sdk_root = sysroot.parent
    if output.is_relative_to(sysroot) or (
            (sdk_root / "sdk-manifest.json").is_file() and output.is_relative_to(sdk_root)):
        raise ValueError("libunwind output must be outside the sysroot and sealed SDK")
    inputs = sdk.sysroot_inputs(sysroot, pie=False)
    env = sdk.safe_environment()
    for name in ("CC", "CXX", "ASM", "CFLAGS", "CPPFLAGS", "CXXFLAGS", "ASMFLAGS",
                 "LDFLAGS", "CMAKE_TOOLCHAIN_FILE", "CMAKE_GENERATOR", "CMAKE_PREFIX_PATH"):
        env.pop(name, None)
    sdk.llvm_tools(llvm_bin, env, exact_token=True)
    tools = {name: llvm_bin / name for name in
             ("clang", "clang++", "ld.lld", "llvm-ar", "llvm-nm", "llvm-ranlib")}
    for name in ("clang", "llvm-ar", "llvm-nm", "llvm-ranlib"):
        banner = subprocess.check_output([tools[name], "--version"], env=env, text=True)
        label = "clang version" if name == "clang" else "LLVM version"
        if not re.search(rf"\b{label} {re.escape(SOURCE_VERSION)}(?=\s|$)", banner):
            raise ValueError(f"{tools[name]} must report {label} {SOURCE_VERSION}")

    with tempfile.TemporaryDirectory(prefix=".dunit-libunwind-", dir=output.parent) as temp:
        scratch = Path(temp)
        tree = extract_source(source, scratch)
        archive, count = build_archive(tree, scratch, sysroot, tools, env, jobs)
        package = scratch / "package"
        (package / "lib").mkdir(parents=True)
        shutil.copyfile(archive, package / "lib/libunwind.a")
        upstream = tree / "libunwind"
        (package / "include").mkdir()
        for header in HEADERS:
            shutil.copyfile(upstream / "include" / header, package / "include" / header)
        shutil.copyfile(upstream / "LICENSE.TXT", package / "LICENSE.TXT")
        binary = build_smoke(package, scratch, sysroot, llvm_bin, tools, env)
        metadata = {
            "target": sdk.TARGET,
            "llvm_version": SOURCE_VERSION,
            "source_sha256": SOURCE_SHA256,
            "sysroot_inputs": inputs,
            "archive_sha256": sdk.digest(archive),
            "smoke_sha256": sdk.digest(binary),
            "compile_commands": count,
            "profile": "static libunwind for Dunit musl ELF; native DWARF backtrace",
        }
        (package / "build.json").write_text(json.dumps(metadata, indent=2, sort_keys=True) + "\n")
        package.rename(output)
    print(f"[LIBUNWIND] {output / 'lib/libunwind.a'} sha256={metadata['archive_sha256']}")
    print(f"[LIBUNWIND] {output / 'overlay'} smoke sha256={metadata['smoke_sha256']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-archive", required=True, type=Path,
                        help=f"official {SOURCE_ROOT}.tar.xz release asset")
    parser.add_argument("--sysroot", required=True, type=Path, help="prepared Dunit musl sysroot")
    parser.add_argument("--llvm-bin", required=True, type=Path, help="official pinned LLVM bin directory")
    parser.add_argument("--output", required=True, type=Path,
                        help="new directory outside the sysroot and sealed SDK; parent must exist")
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
