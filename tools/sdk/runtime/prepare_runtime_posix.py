#!/usr/bin/env python3
"""Build a native mixed C/C++ runtime and authenticated POSIX fixture in both modes."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

from build_compiler_rt import llvm_programs
from build_libunwind import ROOT, sdk, symbols
from build_libcxx_shared import LIBCXX_SONAME
from prepare_cxx_dso_lifecycle import ABI, LIBC, UNWIND, package_file, verify_runtime
from build_shared_libunwind import check_dynamic


FIXTURE = ROOT / "tests/fixtures/cpp20-runtime-posix"
BRIDGE = ROOT / "userspace/ctests"
C_SOURCES = ("native.c", "cpp20_posix_chain_ipc.c")
C_IMPORTS = {"getrandom", "sigaction", "sigpending", "sigprocmask", "sigsuspend"}


def static_profile(profile, sysroot):
    data = json.loads(profile.read_text())
    where = data.get("sysroot") if isinstance(data, dict) else None
    if (not isinstance(where, str) or not where or Path(where).is_absolute()
            or (profile.parent / where).resolve(strict=True) != sysroot):
        raise ValueError("the installed static profile must use the selected SDK's own sysroot")
    # All other profile inputs, identities and contents are checked by the
    # installed SDK tool itself, independently in compile and link.
    return sdk.digest(profile)


def require_runtime_calls(nm, main, native, bridge, env):
    names = subprocess.check_output([nm, "--undefined-only", "--demangle", main], env=env, text=True)
    if "__from_chars_floating_point<double>" not in names:
        raise ValueError("the C++ object does not import the runtime floating-point parser")
    if not C_IMPORTS <= symbols(nm, native, env, undefined=True):
        raise ValueError("the C helper does not import the native libc random and signal calls")
    if "syscall" not in symbols(nm, bridge, env, undefined=True):
        raise ValueError("the C IPC bridge does not import the native syscall wrapper")


def stage_shared(libraries, sysroot, result, env):
    destination = result / "overlay/system/lib"
    unwind, abi, libcxx = libraries
    inputs = sdk.sysroot_inputs(sysroot, pie=True)
    unwind_file, unwind_hash = verify_runtime(unwind, UNWIND, "unwind_sha256", inputs)
    abi_file, abi_hash = verify_runtime(abi, ABI, "abi_sha256", inputs,
                                        dependencies={"unwind_sha256": unwind_hash})
    abi_receipt = json.loads(package_file(abi, "build.json").read_text())
    builtins_hash = abi_receipt.get("builtins_sha256")
    if not isinstance(builtins_hash, str) or not re.fullmatch(r"[a-f0-9]{64}", builtins_hash):
        raise ValueError("shared libc++abi is missing its builtins identity")
    libcxx_file, libcxx_hash = verify_runtime(
        libcxx, LIBCXX_SONAME, "libcxx_sha256", inputs,
        dependencies={"unwind_sha256": unwind_hash, "cxxabi_sha256": abi_hash,
                      "builtins_sha256": builtins_hash})
    selected = (
        (UNWIND, unwind, unwind_file, unwind_hash, (LIBC,)),
        (ABI, abi, abi_file, abi_hash, (UNWIND, LIBC)),
        (LIBCXX_SONAME, libcxx, libcxx_file, libcxx_hash, (ABI, UNWIND, LIBC)),
    )
    destination.mkdir(parents=True)
    receipt = {}
    for soname, package, library, digest, needed in selected:
        out = destination / soname
        shutil.copyfile(library, out)
        if sdk.digest(out) != digest:
            raise ValueError(f"{soname} changed during staging")
        check_dynamic(out, env, soname=soname, needed=needed)
        shutil.copyfile(package_file(package, "LICENSE.TXT"), result / f"LICENSE.{soname}.TXT")
        receipt[soname] = digest

    headers = (libcxx / "include/c++/v1").resolve(strict=True)
    if not headers.is_dir() or not headers.is_relative_to(libcxx):
        raise ValueError("shared libc++ headers escape their producer package")
    fingerprints = {}
    for entry in sorted(headers.rglob("*")):
        if entry.is_symlink() or (not entry.is_file() and not entry.is_dir()):
            raise ValueError(f"unsupported libc++ header entry: {entry}")
        if entry.is_file():
            fingerprints[entry.relative_to(headers).as_posix()] = sdk.digest(entry)
    if not {"__config_site", "string", "vector", "charconv"} <= fingerprints.keys():
        raise ValueError("incomplete shared libc++ header package")
    definitions = set((headers / "__config_site").read_text().splitlines())
    if not {"#define _LIBCPP_HAS_MUSL_LIBC 1", "#define _LIBCPP_ABI_VERSION 1"} <= definitions:
        raise ValueError("shared headers do not describe the native libc++ ABI profile")
    receipt["headers_sha256"] = hashlib.sha256(json.dumps(fingerprints, sort_keys=True).encode()).hexdigest()
    receipt["builtins_sha256"] = builtins_hash
    return headers, receipt


def run_trace(command, env, *, cwd=None):
    return subprocess.check_output(command, cwd=cwd, env=env, text=True, stderr=subprocess.STDOUT)


def prepare(installed_sdk, profile, llvm_bin, libraries, output):
    installed_sdk, profile, llvm_bin = (p.resolve(strict=True) for p in (installed_sdk, profile, llvm_bin))
    libraries = tuple(p.resolve(strict=True) for p in libraries)
    if output.is_symlink() or output.exists():
        raise ValueError(f"output directory already exists: {output}")
    output = output.resolve()
    if any(output.is_relative_to(path) for path in (installed_sdk, llvm_bin, *libraries)):
        raise ValueError("output must be outside read-only SDK, LLVM and runtime inputs")

    sysroot = (installed_sdk / "sysroot").resolve(strict=True)
    if not sysroot.is_dir() or not sysroot.is_relative_to(installed_sdk):
        raise ValueError("the native sysroot must be inside the installed SDK")
    compiler = package_file(sysroot, "bin/x86_64-dunit-cc")
    installed_driver = package_file(installed_sdk, "tools/sdk/dunit_cxx_runtime.py")
    profile_hash = static_profile(profile, sysroot)
    env = sdk.safe_environment()
    env["LC_ALL"] = "C"
    env["CC"] = "cc"
    clang, lld = sdk.llvm_tools(llvm_bin, env, exact_token=True)
    nm = llvm_programs(llvm_bin, env)["llvm-nm"]
    resource = Path(run_trace([clang, "--no-default-config", "-print-resource-dir"], env).strip()) / "include"
    outputs = {}
    with tempfile.TemporaryDirectory(prefix=".dunit-runtime-posix-", dir=output.parent) as temp:
        scratch = Path(temp)
        result = scratch / "result"
        app = result / "overlay/app"
        app.mkdir(parents=True)

        source = scratch / "external mixed project"
        shutil.copytree(FIXTURE, source)
        for file in ("cpp20_posix_chain_ipc.h", "cpp20_posix_chain_ipc.c"):
            shutil.copyfile(BRIDGE / file, source / file)
        system = result / "overlay/system/lib"
        headers, dynamic_inputs = stage_shared(libraries, sysroot, result, env)
        for mode, option in (("static", "-fno-pic"), ("pie", "-fPIE")):
            build = scratch / mode
            build.mkdir()
            main = build / "main.o"
            fixture = app / f"cpp20_runtime_posix_{mode}"
            objects = [build / f"{Path(file).stem}.o" for file in C_SOURCES]
            for file, obj in zip(C_SOURCES, objects):
                subprocess.run([compiler, "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror",
                                option, "-c", source / file, "-o", obj], env=env, check=True)
                sdk.require_elf(obj, 1)
            if mode == "static":
                step = ["--profile", profile, "--llvm-bin", llvm_bin, "--trace"]
                compiled = run_trace([sys.executable, installed_driver, "compile", *step,
                                      "-o", main, source / "main.cpp"], env)
            else:
                compiled = run_trace([*sdk.compile_command(clang, sysroot, pie=True, trace=True),
                                      "-I", headers, "-isystem", resource, "-fexceptions", "-frtti",
                                      "-fasynchronous-unwind-tables", "-Werror",
                                      "-c", source / "main.cpp", "-o", main], env)
                sdk.require_elf(main, 1)
            require_runtime_calls(nm, main, *objects, env)
            if mode == "static":
                linked = run_trace([sys.executable, installed_driver, "link", *step,
                                    "-o", fixture, main, *objects], env)
                if not re.search(r"/libc\+\+\.a\(charconv\.cpp\.(?:o|obj)\)", linked):
                    raise ValueError("the static link did not select the real libc++ charconv object")
                sdk.require_profile_image(fixture, False)
                subprocess.run([sys.executable, ROOT / "tools/check_userspace_elf.py", fixture], env=env, check=True)
            else:
                linked = run_trace([*sdk.link_command(lld, sysroot, pie=True, trace=True),
                                    "--no-allow-shlib-undefined", "--eh-frame-hdr", "-o", fixture, "Scrt1.o",
                                    "crti.o", main, *objects, system / LIBCXX_SONAME, system / ABI, system / UNWIND,
                                    LIBC, "crtn.o"], env, cwd=sysroot / "lib")
                check_dynamic(fixture, env, interp=sdk.INTERPRETER,
                              needed=(LIBCXX_SONAME, ABI, UNWIND, LIBC))
            metadata = run_trace(["readelf", "--wide", "-l", "-d", fixture], env)
            (result / f"{mode}.log").write_text(compiled + linked + metadata)
            outputs[mode] = sdk.digest(fixture)
        receipt = {"target": sdk.TARGET, "llvm_version": sdk.LLVM_VERSION,
                   "static_profile_sha256": profile_hash, "native_sysroot": sdk.sysroot_inputs(sysroot, pie=True),
                   "shared_inputs": dynamic_inputs, "fixture_sha256": outputs}
        (result / "build.json").write_text(json.dumps(receipt, sort_keys=True, indent=2) + "\n")
        result.rename(output)
    for mode, digest in outputs.items():
        print(f"[CPP20-RUNTIME-POSIX] {mode} native ELF sha256={digest}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk", type=Path, required=True, help="installed standalone Dunit SDK with static runtime tool")
    parser.add_argument("--static-profile", type=Path, required=True)
    parser.add_argument("--llvm-bin", type=Path, required=True)
    parser.add_argument("--shared-unwind-package", type=Path, required=True)
    parser.add_argument("--shared-abi-package", type=Path, required=True)
    parser.add_argument("--shared-cxx-package", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        prepare(args.sdk, args.static_profile, args.llvm_bin,
                (args.shared_unwind_package, args.shared_abi_package, args.shared_cxx_package), args.output)
    except subprocess.CalledProcessError as error:
        parser.error(error.stdout or str(error))
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
