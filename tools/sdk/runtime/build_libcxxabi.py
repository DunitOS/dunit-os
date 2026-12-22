#!/usr/bin/env python3
"""Build standalone static libc++abi and a native Dunit exception fixture."""

import argparse
import json
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile

from build_compiler_rt import (
    ARCHIVE as BUILTINS, SOURCE_ROOT, SOURCE_SHA256, SOURCE_VERSION,
    extract_source, llvm_programs, require_probe_paths, sdk,
)

from prepare_builtins_smoke import readelf_metadata


ROOT = Path(__file__).resolve().parents[3]
SOURCE_TREES = ("cmake", "llvm/cmake", "runtimes", "third-party", "libunwind", "libcxxabi", "libcxx")
UNWIND = "lib/libunwind.a"
ABI = "lib/libc++abi.a"
ABI_SYMBOLS = {"__cxa_throw", "__cxa_rethrow", "__cxa_begin_catch", "__gxx_personality_v0"}


def verified_archive(package, relative, sysroot_inputs=None):
    archive = package / relative
    metadata = package / "build.json"
    if not archive.resolve(strict=True).is_relative_to(package):
        raise ValueError(f"runtime archive escapes its package: {archive}")
    if not metadata.resolve(strict=True).is_relative_to(package):
        raise ValueError(f"runtime receipt escapes its package: {metadata}")
    sdk.require_archive(archive)
    expected = {"target": sdk.TARGET, "llvm_version": SOURCE_VERSION,
                "source_sha256": SOURCE_SHA256, "archive_sha256": sdk.digest(archive)}
    if sysroot_inputs is not None:
        expected["sysroot_inputs"] = sysroot_inputs
    actual = json.loads(metadata.read_text())
    if not isinstance(actual, dict) or any(actual.get(key) != value for key, value in expected.items()):
        raise ValueError(f"runtime provenance mismatch: {package}")
    return archive


def exported_symbols(llvm_nm, path, env):
    stdout = subprocess.check_output(
        [llvm_nm, "--defined-only", "--extern-only", "--format=posix", path], env=env, text=True,
    )
    return {parts[0] for line in stdout.splitlines() if (parts := line.split())}



def audit_compile_commands(records, sysroot):
    commands = [record for record in records if "cxxabi_static_objects.dir/" in record["command"]]
    if not commands:
        raise ValueError("the upstream build produced no libc++abi compile commands")
    required = {f"--target={sdk.TARGET}", f"--sysroot={sysroot}", "--no-default-config",
                "-fPIC", "-nostdinc"}
    for record in commands:
        args = shlex.split(record["command"])
        include = any(flag == "-isystem" and value == str(sysroot / "include")
                      for flag, value in zip(args, args[1:]))
        if not required <= set(args) or not include:
            source = Path(record["file"]).name
            raise ValueError(f"libc++abi compile lacks isolated Dunit sysroot, target or PIC flags: {source}")
    return len(commands)

def compile_archive(tree, output, sysroot, tools, env, jobs):
    # The runtimes try-compiles are static archives, so discovery of linker
    # symbols via CMake would be optimistic. Check the real libc exports and
    # avoid declaring separate dl/pthread libraries where Dunit libc owns them.
    libc = exported_symbols(tools["llvm-nm"], sysroot / "lib/libc.a", env)
    if not {"fopen", "dladdr", "pthread_once", "pthread_mutex_lock"} <= libc:
        raise ValueError("the Dunit sysroot does not provide libc, dl and pthread exports")
    resource = Path(subprocess.check_output(
        [tools["clang"], "--no-default-config", "-print-resource-dir"],
        env=env, text=True,
    ).strip()).resolve(strict=True)
    require_probe_paths(resource)
    if not (resource / "include/stddef.h").is_file():
        raise ValueError(f"missing compiler resource headers under {resource}")
    flags = shlex.join(("--no-default-config", "-nostdinc", "-isystem", str(sysroot / "include"),
                        "-isystem", str(resource / "include"), "-march=x86-64", "-D_GNU_SOURCE",
                        "-fasynchronous-unwind-tables", f"-ffile-prefix-map={tree.parent}=.",
                        f"-ffile-prefix-map={sysroot}=/dunit/sysroot",
                        f"-ffile-prefix-map={resource}=/dunit/clang-resource"))
    config = {
        "CMAKE_BUILD_TYPE": "Release",
        "CMAKE_SYSTEM_NAME": "Linux",  # POSIX CMake platforms, not the compiler target.
        "CMAKE_SYSTEM_PROCESSOR": "x86_64",
        "CMAKE_TRY_COMPILE_TARGET_TYPE": "STATIC_LIBRARY",
        "CMAKE_POSITION_INDEPENDENT_CODE": "ON",
        "CMAKE_SYSROOT": sysroot,
        "CMAKE_C_COMPILER": tools["clang"],
        "CMAKE_CXX_COMPILER": tools["clang++"],
        "CMAKE_ASM_COMPILER": tools["clang"],
        "CMAKE_C_COMPILER_TARGET": sdk.TARGET,
        "CMAKE_CXX_COMPILER_TARGET": sdk.TARGET,
        "CMAKE_ASM_COMPILER_TARGET": sdk.TARGET,
        "CMAKE_C_FLAGS": flags,
        "CMAKE_CXX_FLAGS": flags,
        "CMAKE_ASM_FLAGS": flags,
        "CMAKE_AR": tools["llvm-ar"],
        "CMAKE_RANLIB": tools["llvm-ranlib"],
        "CMAKE_NM": tools["llvm-nm"],
        "CMAKE_EXPORT_COMPILE_COMMANDS": "ON",
        # Header generation and upstream target prerequisites; this recipe
        # only publishes libc++abi, not libc++ or the in-tree unwinder.
        "LLVM_ENABLE_RUNTIMES": "libunwind;libcxxabi;libcxx",
        "LLVM_INCLUDE_TESTS": "OFF",
        "LIBCXXABI_ENABLE_EXCEPTIONS": "ON",
        "LIBCXXABI_USE_LLVM_UNWINDER": "ON",
        "LIBCXXABI_ENABLE_STATIC_UNWINDER": "OFF",
        "LIBCXXABI_HAS_PTHREAD_LIB": "OFF",
        "LIBCXXABI_HAS_CXA_THREAD_ATEXIT_IMPL": "ON" if "__cxa_thread_atexit_impl" in libc else "OFF",
        "LIBCXX_HAS_MUSL_LIBC": "ON",
        "LIBCXX_HAS_PTHREAD_API": "ON",
        "LIBCXXABI_HAS_PTHREAD_API": "ON",
    }
    for runtime in ("LIBUNWIND", "LIBCXXABI", "LIBCXX"):
        config.update({f"{runtime}_ENABLE_SHARED": "OFF", f"{runtime}_ENABLE_STATIC": "ON",
                       f"{runtime}_INCLUDE_TESTS": "OFF", f"{runtime}_USE_COMPILER_RT": "ON"})
    subprocess.run(["cmake", "-S", tree / "runtimes", "-B", output, "-G", "Ninja",
                    *(f"-D{name}={value}" for name, value in config.items())], env=env, check=True)
    commands = json.loads((output / "compile_commands.json").read_text())
    count = audit_compile_commands(commands, sysroot)
    subprocess.run(["cmake", "--build", output, "--target", "cxxabi_static", "--parallel", str(jobs)],
                   env=env, check=True)
    artifact = output / ABI
    sdk.require_archive(artifact)
    if not ABI_SYMBOLS <= exported_symbols(tools["llvm-nm"], artifact, env):
        raise ValueError("libc++abi archive is missing the exception implementation")
    return artifact, count


def link_smoke(result, scratch, sysroot, llvm_bin, abi, unwind, builtins, env):
    clang, lld = sdk.llvm_tools(llvm_bin, env, exact_token=True)
    objects = []
    for name in ("cpp20_cxxabi", "cpp20_cxxabi_throw"):
        source = ROOT / f"userspace/ctests/{name}.cpp"
        obj = scratch / f"{name}.o"
        subprocess.run([*sdk.compile_command(clang, sysroot, pie=False, trace=False),
                        "-fexceptions", "-frtti", "-Werror", "-c", source, "-o", obj],
                       env=env, check=True)
        sdk.require_elf(obj, 1)
        objects.append(obj)
    fixture = result / "overlay/app/cpp20_cxxabi"
    fixture.parent.mkdir(parents=True)
    trace = subprocess.run(
        [*sdk.link_command(lld, sysroot, pie=False, trace=True), "--eh-frame-hdr", "-o", fixture,
         "crt1.o", "crti.o", *objects, abi, unwind, builtins, "libc.a", "crtn.o"],
        cwd=sysroot / "lib", env=env, check=True, stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT, text=True,
    ).stdout
    for member in (f"{abi}(cxa_exception.cpp.o)", f"{abi}(cxa_personality.cpp.o)",
                   f"{unwind}(UnwindLevel1.c.obj)", f"{unwind}(UnwindRegistersRestore.S.obj)"):
        if member not in trace:
            raise ValueError(f"native link selected no matching runtime member: {member}")
    subprocess.run([sys.executable, ROOT / "tools/check_userspace_elf.py", fixture], env=env, check=True)
    phdrs = readelf_metadata(fixture, env)
    if "GNU_EH_FRAME" not in phdrs or "INTERP" in phdrs:
        raise ValueError("static fixture lacks a GNU unwind-table header or has PT_INTERP")
    (result / "smoke-link.log").write_text(trace + phdrs)
    return fixture


def build(args):
    sysroot = args.sysroot.resolve(strict=True)
    llvm_bin = args.llvm_bin.resolve(strict=True)
    unwind = args.libunwind_package.resolve(strict=True)
    builtins = args.builtins_package.resolve(strict=True)
    if args.output.is_symlink() or args.output.exists():
        raise ValueError(f"output directory already exists: {args.output}")
    output = args.output.resolve()
    sdk_root = sysroot.parent
    if (any(output.is_relative_to(path) for path in (sysroot, unwind, builtins))
            or ((sdk_root / "sdk-manifest.json").is_file() and output.is_relative_to(sdk_root))):
        raise ValueError("output must be outside the sysroot, sealed SDK and runtime inputs")
    require_probe_paths(output.parent, sysroot, llvm_bin)
    inputs = sdk.sysroot_inputs(sysroot, pie=False)
    unwind = verified_archive(unwind, UNWIND, inputs)
    builtins = verified_archive(builtins, BUILTINS)
    env = sdk.safe_environment()
    for name in ("CC", "CXX", "ASM", "CFLAGS", "CPPFLAGS", "CXXFLAGS", "ASMFLAGS",
                 "LDFLAGS", "CMAKE_TOOLCHAIN_FILE", "CMAKE_GENERATOR", "CMAKE_PREFIX_PATH"):
        env.pop(name, None)
    tools = llvm_programs(llvm_bin, env)
    with tempfile.TemporaryDirectory(prefix=".dunit-libcxxabi-", dir=output.parent) as temp:
        scratch = Path(temp)
        tree = extract_source(args.source_archive, scratch, SOURCE_TREES)
        artifact, commands = compile_archive(tree, scratch / "build", sysroot, tools, env, args.jobs)
        result = scratch / "result"
        fixture = link_smoke(result, scratch, sysroot, llvm_bin, artifact, unwind, builtins, env)
        (result / "lib").mkdir()
        (result / "include").mkdir()
        shutil.copyfile(artifact, result / ABI)
        shutil.copyfile(tree / "libcxxabi/LICENSE.TXT", result / "LICENSE.TXT")
        for header in ("cxxabi.h", "__cxxabi_config.h"):
            shutil.copyfile(tree / "libcxxabi/include" / header, result / "include" / header)
        metadata = {
            "target": sdk.TARGET, "llvm_version": SOURCE_VERSION, "source_sha256": SOURCE_SHA256,
            "archive_sha256": sdk.digest(artifact), "compile_commands": commands,
            "sysroot_inputs": inputs, "unwind_sha256": sdk.digest(unwind),
            "builtins_sha256": sdk.digest(builtins), "smoke_sha256": sdk.digest(fixture),
        }
        (result / "build.json").write_text(json.dumps(metadata, indent=2, sort_keys=True) + "\n")
        result.rename(output)
    print(f"[CXXABI] {output / ABI} sha256={metadata['archive_sha256']}")
    print(f"[CXXABI] {output / 'overlay/app/cpp20_cxxabi'} sha256={metadata['smoke_sha256']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-archive", required=True, type=Path,
                        help=f"official {SOURCE_ROOT}.tar.xz release asset")
    parser.add_argument("--sysroot", required=True, type=Path)
    parser.add_argument("--llvm-bin", required=True, type=Path)
    parser.add_argument("--libunwind-package", required=True, type=Path)
    parser.add_argument("--builtins-package", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path,
                        help="new directory outside input packages; parent must exist")
    parser.add_argument("--jobs", type=int, default=4)
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    try:
        build(args)
    except subprocess.CalledProcessError as error:
        parser.error(error.stdout or str(error))
    except (OSError, ValueError, tarfile.TarError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
