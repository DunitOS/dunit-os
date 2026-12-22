#!/usr/bin/env python3
"""Build a static libc++ smoke from verified Dunit runtime packages."""

import argparse
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from build_libcxx import BUILTINS, LIBCXX, LIBCXXABI, LIBUNWIND, ROOT
from build_libcxx import llvm_programs, load_package, sdk


def validated_headers(directory, expected, description):
    package = directory.resolve(strict=True)
    headers = (package / "include/c++/v1").resolve(strict=True)
    if not headers.is_dir() or not headers.is_relative_to(package):
        raise ValueError(f"libc++ header directory escapes its package: {headers}")
    for path in headers.rglob("*"):
        if path.is_symlink() and (path.is_dir() or not path.resolve(strict=True).is_relative_to(headers)):
            raise ValueError(f"unsupported libc++ header symlink: {path}")
    config = (headers / "__config_site").read_text()
    if any(f"#define {macro} 1\n" not in config for macro in expected):
        raise ValueError(f"libc++ headers do not describe the {description}")
    return headers


def require_link_members(linked, libcxx, libcxx_members, libc_members):
    for member in libcxx_members:
        if not re.search(rf"^{re.escape(str(libcxx))}\({re.escape(member)}\.(?:o|obj)\)$",
                         linked, re.MULTILINE):
            raise ValueError(f"fixture did not select {member} from target libc++")
    lines = set(linked.splitlines())
    for member in libc_members:
        if f"libc.a({member}.lo)" not in lines:
            raise ValueError(f"fixture did not select {member} from native musl")


def prepare(sysroot, llvm_bin, builtins_package, unwind_package, abi_package, libcxx_package, output,
            *, source, app, headers_for, libcxx_members, libc_members, check_elf=None, compile_flags=()):
    if output.is_symlink() or output.exists():
        raise ValueError(f"output directory already exists: {output}")
    sysroot = sysroot.resolve(strict=True)
    llvm_bin = llvm_bin.resolve(strict=True)
    output = output.resolve()
    sdk_root = sysroot.parent
    packages = (builtins_package, unwind_package, abi_package, libcxx_package)
    if (output.is_relative_to(sysroot)
            or (sdk_root / "sdk-manifest.json").is_file() and output.is_relative_to(sdk_root)
            or any(output.is_relative_to(directory.resolve(strict=True)) for directory in packages)):
        raise ValueError("smoke output must be outside the sysroot, sealed SDK and runtime packages")

    inputs = sdk.sysroot_inputs(sysroot, pie=False)
    builtins, builtins_sha = load_package(builtins_package, BUILTINS)
    unwind, unwind_sha = load_package(unwind_package, LIBUNWIND, sysroot_inputs=inputs)
    abi, abi_sha = load_package(abi_package, LIBCXXABI, sysroot_inputs=inputs,
                               unwind_sha256=unwind_sha, builtins_sha256=builtins_sha)
    libcxx, libcxx_sha = load_package(libcxx_package, f"lib/{LIBCXX}", sysroot_inputs=inputs,
                                    cxxabi_sha256=abi_sha, unwind_sha256=unwind_sha,
                                    builtins_sha256=builtins_sha)
    headers = headers_for(libcxx_package)
    env = sdk.safe_environment()
    env["LC_ALL"] = "C"
    tools = llvm_programs(llvm_bin, env)
    _, lld = sdk.llvm_tools(llvm_bin, env, exact_token=True)
    resource = Path(subprocess.check_output([tools["clang"], "--no-default-config", "-print-resource-dir"],
                                            env=env, text=True).strip()).resolve(strict=True)
    if not (resource / "include/stddef.h").is_file():
        raise ValueError(f"missing compiler resource headers under {resource}")
    with tempfile.TemporaryDirectory(prefix=".dunit-libcxx-smoke-", dir=output.parent) as temp:
        scratch = Path(temp)
        result = scratch / "result"
        executable = result / "overlay/app" / app
        executable.parent.mkdir(parents=True)
        profile = sdk.emit_profile(sysroot, scratch / "profiles", "static")
        obj = scratch / "smoke.o"
        sdk.profile_step(profile, llvm_bin, [source], obj, compile_only=True, trace=True,
                         compile_flags=["-D_GNU_SOURCE", "-I", str(headers), "-isystem", str(resource / "include"),
                                        "-fasynchronous-unwind-tables", *compile_flags])
        start, libc = sdk.startup(False)
        link = sdk.link_command(lld, sysroot, False, True)
        linked = subprocess.check_output([*link, "--eh-frame-hdr", "-o", executable, start, "crti.o",
                                          obj, libcxx, abi, unwind, builtins, libc, "crtn.o"],
                                         cwd=sysroot / "lib", env=env, text=True)
        require_link_members(linked, libcxx, libcxx_members, libc_members)
        sdk.require_profile_image(executable, False)
        subprocess.run([sys.executable, ROOT / "tools/check_userspace_elf.py", executable],
                       env=env, check=True)
        if check_elf:
            check_elf(subprocess.check_output(
                ["readelf", "--wide", "--program-headers", executable], env=env, text=True))
        report = {
            "target": sdk.TARGET, "llvm_version": sdk.LLVM_VERSION, "sysroot_inputs": inputs,
            "builtins_sha256": builtins_sha, "unwind_sha256": unwind_sha, "cxxabi_sha256": abi_sha,
            "cxx_sha256": libcxx_sha, "smoke_sha256": sdk.digest(executable),
        }
        (result / "build.json").write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
        result.rename(output)
    return report["smoke_sha256"]


def runtime_parser(description):
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("--sysroot", required=True, type=Path)
    parser.add_argument("--llvm-bin", required=True, type=Path)
    parser.add_argument("--builtins-package", required=True, type=Path)
    parser.add_argument("--unwind-package", required=True, type=Path)
    parser.add_argument("--cxxabi-package", required=True, type=Path)
    parser.add_argument("--libcxx-package", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path, help="new directory for native overlay and receipt")
    return parser
