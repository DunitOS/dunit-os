#!/usr/bin/env python3
"""Build a native PIE and a runtime-loaded C++ lifecycle fixture."""

import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from build_compiler_rt import llvm_programs
from build_libunwind import HEADERS, ROOT, SOURCE_SHA256, SOURCE_VERSION, sdk, symbols
from build_shared_libunwind import UNWIND, check_dynamic


FIXTURE = ROOT / "tests/fixtures/cpp20-dso-lifecycle"
APP = "cpp20_dso_lifecycle"
PLUGIN = "libdunit_cxx_lifecycle.so.1"
ABI = "libc++abi.so.1"
LIBC = "libc.so"
ENTRY = "dunit_cxx_lifecycle_exercise"


def package_file(package, relative):
    file = (package / relative).resolve(strict=True)
    if not file.is_relative_to(package) or not file.is_file():
        raise ValueError(f"invalid or escaping runtime input: {package / relative}")
    return file


def verify_runtime(package, name, digest_key, inputs, *, dependencies=None):
    library = package_file(package, f"lib/{name}")
    receipt = json.loads(package_file(package, "build.json").read_text())
    digest = sdk.digest(library)
    expected = {"target": sdk.TARGET, "llvm_version": SOURCE_VERSION,
                "source_sha256": SOURCE_SHA256, "sysroot_inputs": inputs,
                "soname": name, digest_key: digest}
    expected.update(dependencies or {})
    if not isinstance(receipt, dict) or any(receipt.get(k) != v for k, v in expected.items()):
        raise ValueError(f"{name} runtime provenance mismatch: {package}")
    return library, digest


def require_init_array(info):
    if (len(re.findall(r"\(INIT_ARRAY\)", info)) != 1
            or re.findall(r"\(INIT_ARRAYSZ\)\s+(\d+) \(bytes\)", info) != ["8"]):
        raise ValueError("expected exactly one C++ entry in DT_INIT_ARRAY")


def build(sysroot, llvm_bin, unwind_package, abi_package, output):
    sysroot, llvm_bin, unwind_package, abi_package = (
        p.resolve(strict=True) for p in (sysroot, llvm_bin, unwind_package, abi_package))
    if output.is_symlink() or output.exists():
        raise ValueError(f"output directory already exists: {output}")
    output = output.resolve()
    sdk_root = sysroot.parent
    if (any(output.is_relative_to(p) for p in (sysroot, unwind_package, abi_package))
            or ((sdk_root / "sdk-manifest.json").is_file() and output.is_relative_to(sdk_root))):
        raise ValueError("output must be outside the sysroot, sealed SDK and runtime packages")

    inputs = sdk.sysroot_inputs(sysroot, pie=True)
    env = sdk.safe_environment()
    env["LC_ALL"] = "C"
    programs = llvm_programs(llvm_bin, env)
    clang, lld = sdk.llvm_tools(llvm_bin, env, exact_token=True)
    unwind, unwind_digest = verify_runtime(unwind_package, UNWIND, "unwind_sha256", inputs)
    abi, abi_digest = verify_runtime(abi_package, ABI, "abi_sha256", inputs,
                                     dependencies={"unwind_sha256": unwind_digest})

    with tempfile.TemporaryDirectory(prefix=".dunit-cxx-dso-", dir=output.parent) as temp:
        scratch = Path(temp)
        include = scratch / "include"
        include.mkdir()
        for header in HEADERS:
            shutil.copyfile(package_file(unwind_package, f"include/{header}"), include / header)

        main, plugin = scratch / "main.o", scratch / "plugin.o"
        compile_args = sdk.compile_command(clang, sysroot, pie=True, trace=False)
        subprocess.run([*compile_args, "-D_GNU_SOURCE", "-Werror", "-c", FIXTURE / "main.cpp", "-o", main],
                       env=env, check=True)
        # musl retains dlopen objects until process exit, so Clang may safely
        # register this global destructor with the native process atexit.
        subprocess.run([*compile_args, "-D_GNU_SOURCE", "-Werror", "-fPIC", "-frtti",
                        "-fno-use-cxa-atexit", "-fvisibility=hidden", "-fasynchronous-unwind-tables",
                        "-fomit-frame-pointer", "-I", include, "-c", FIXTURE / "plugin.cpp", "-o", plugin],
                       env=env, check=True)
        for obj in (main, plugin):
            sdk.require_elf(obj, 1)
        if not {"__dynamic_cast", "_Unwind_Backtrace", "_Unwind_GetIP", "atexit"} <= symbols(
                programs["llvm-nm"], plugin, env, undefined=True):
            raise ValueError("expected actual RTTI, LLVM unwind and process-exit imports")

        package = scratch / "package"
        system = package / "overlay/system/lib"
        exe = package / "overlay/app" / APP
        system.mkdir(parents=True)
        exe.parent.mkdir(parents=True)
        for name, file, digest in ((UNWIND, unwind, unwind_digest), (ABI, abi, abi_digest)):
            dest = system / name
            shutil.copyfile(file, dest)
            if sdk.digest(dest) != digest:
                raise ValueError(f"{name} changed during staging")
        check_dynamic(system / UNWIND, env, soname=UNWIND, needed=(LIBC,))
        check_dynamic(system / ABI, env, soname=ABI, needed=(UNWIND, LIBC))
        shutil.copyfile(package_file(unwind_package, "LICENSE.TXT"), package / "LICENSE.libunwind.TXT")
        shutil.copyfile(package_file(abi_package, "LICENSE.TXT"), package / "LICENSE.libcxxabi.TXT")

        dso = system / PLUGIN
        dso_flags = sdk.link_command(lld, sysroot, pie=False, trace=False)
        dso_flags.remove("-static")
        subprocess.run([*dso_flags, "--shared", "--no-allow-shlib-undefined", "--eh-frame-hdr",
                        "--soname", PLUGIN, "-o", dso, plugin, system / ABI, system / UNWIND, LIBC],
                       cwd=sysroot / "lib", env=env, check=True)
        check_dynamic(dso, env, soname=PLUGIN, needed=(ABI, UNWIND, LIBC))
        dynamic = subprocess.check_output(["readelf", "--wide", "-d", dso], text=True, env=env)
        require_init_array(dynamic)
        exports = subprocess.check_output([programs["llvm-nm"], "--dynamic", "--defined-only",
                                           "--format=posix", dso], text=True, env=env)
        if {line.split()[0] for line in exports.splitlines() if line.strip()} != {ENTRY}:
            raise ValueError("the fixture must only export its explicit dlsym entry point")

        subprocess.run([*sdk.link_command(lld, sysroot, pie=True, trace=False), "--eh-frame-hdr",
                        "-o", exe, "Scrt1.o", "crti.o", main, LIBC, "crtn.o"],
                       cwd=sysroot / "lib", env=env, check=True)
        check_dynamic(exe, env, interp=sdk.INTERPRETER, needed=(LIBC,))
        receipt = {"target": sdk.TARGET, "llvm_version": SOURCE_VERSION, "source_sha256": SOURCE_SHA256,
                   "sysroot_inputs": inputs, "unwind_sha256": unwind_digest,
                   "abi_sha256": abi_digest, "plugin_sha256": sdk.digest(dso),
                   "smoke_sha256": sdk.digest(exe),
                   "unwind_headers": {name: sdk.digest(include / name) for name in HEADERS}}
        (package / "build.json").write_text(json.dumps(receipt, sort_keys=True, indent=2) + "\n")
        package.rename(output)
    print(f"[CXX-LIFECYCLE] {output / 'overlay'} PIE sha256={receipt['smoke_sha256']}, "
          f"DSO sha256={receipt['plugin_sha256']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sysroot", type=Path, required=True)
    parser.add_argument("--llvm-bin", type=Path, required=True)
    parser.add_argument("--libunwind-package", type=Path, required=True)
    parser.add_argument("--libcxxabi-shared-package", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        build(args.sysroot, args.llvm_bin, args.libunwind_package, args.libcxxabi_shared_package, args.output)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
