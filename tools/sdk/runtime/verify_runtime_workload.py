#!/usr/bin/env python3
"""Audit the native mixed C/C++ runtime workload and its chosen libc++ package."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
from typing import NamedTuple

ROOT = Path(__file__).resolve().parents[3]
sys.dont_write_bytecode = True
sys.path.insert(0, str(ROOT / "tools"))

from build_compiler_rt import llvm_programs, sdk
from build_libcxx_shared import LIBCXX_SONAME, require_filesystem_symbols
from build_libcxxabi import TLS_ENTRY, TLS_PROVIDER, strong_archive_function, verify_tls_archive
from build_libcxxabi_shared import (
    ABI_SONAME, LIBC, UNWIND_SONAME, dynamic_symbols, strong_dynamic_function, verify_image,
)
from dunit_cxx_runtime import package_file
from dunit_cxx_runtime_project import context as project_context
from release_archive import DEFAULT_ARCHIVE, load_release_archive

BRIDGE = "libdunit_runtime_workload_bridge.so.1"
LIBS = [LIBCXX_SONAME, ABI_SONAME, UNWIND_SONAME, LIBC]
APP_PATHS = {
    "static-filesystem": "/app/cpp20_runtime_workload_static",
    "dynamic": "/app/cpp20_runtime_workload_dynamic",
    "dynamic-filesystem": "/app/cpp20_runtime_workload_dynamic_filesystem",
}


class Lineage(NamedTuple):
    libc_a_sha256: str
    libc_so_sha256: str
    native_tls: bool


# Explicit artifact families; never infer or override one from caller bytes.
LINEAGES = {
    "stock-da0463d6": Lineage("650d3c6f83b53015febd288b7f3d68941617e3a02fc401c90fc39e01dd3056dc",
                             "aa7bfc975702613a8b50a65e81ddf36f20abbeeeb6e48b787b441f44cefe6dfa", False),
    "native-tls-7492af8": Lineage("5d7b25547537849f735c0bea1eca5dd7876480eb5d9e253a0ac08ad9f4e417e9",
                                  "88f2a0b6834a7ef3edf0d6b604d080e99c0db62befd85d657bd4781bb5b71163", True),
}


class RuntimeProject(NamedTuple):
    sysroot: Path
    abi_package: Path
    files: dict[str, Path]
    inputs: dict[str, dict[str, str]]


DSO_NAMES = {"libcxx": LIBCXX_SONAME, "libcxxabi": ABI_SONAME, "libunwind": UNWIND_SONAME}
FIXTURE = ROOT / "tests/fixtures/cpp20-runtime-workload"
FIXTURE_FILES = ("CMakeLists.txt", "bridge.cpp", "bridge.hpp", "main.cpp", "native_clock.c", "native_clock.h")
WORKERS = ("workload_start_bridge_thread", "workload_worker", "workload_clocks")
# Pinned LLVM 23.1.5 ABI v1, non-Linux x86_64: unsigned is not the
# 64-bit contention type, so the two callers use the global table ABI.
ATOMIC_WAIT = ("std::__1::__atomic_monitor_global(", "std::__1::__atomic_wait_global_table(")
ATOMIC_NOTIFY = "std::__1::__atomic_notify_all_global_table("
CV_CLOCK = ("std::__1::condition_variable::notify_all(", "std::__1::chrono::steady_clock::now(",
            "std::__1::chrono::system_clock::now(")


def project_provider(profile, mode, llvm, env):
    runtime_mode, sysroot, source, packages, _, _, _, files, headers = project_context(profile, llvm, env)
    if runtime_mode != ("dynamic" if mode.startswith("dynamic") else "static"):
        raise ValueError("workload mode does not match the selected installed SDK project profile")
    filesystem = mode.endswith("filesystem")
    receipt = json.loads(package_file(packages["libcxx"], "build.json").read_text())
    config = [line for line in (headers / "__config_site").read_text().splitlines()
              if line.startswith("#define _LIBCPP_HAS_FILESYSTEM ")]
    if (receipt.get("filesystem", False) is not filesystem
            or config != [f"#define _LIBCPP_HAS_FILESYSTEM {int(filesystem)}"]):
        raise ValueError("select the exact libc++ filesystem mode for this workload")
    for name in FIXTURE_FILES:
        if sdk.digest(package_file(source, name)) != sdk.digest(FIXTURE / name):
            raise ValueError(f"project profile does not select the exact workload source: {name}")
    inputs = {name: {"library_sha256": sdk.digest(path),
                     "receipt_sha256": sdk.digest(package_file(packages[name], "build.json"))}
              for name, path in files.items()}
    return RuntimeProject(sysroot, packages["libcxxabi"], files, inputs)


def require_pair(lineage, paired_profile):
    if lineage.native_tls and paired_profile is None:
        raise ValueError("native TLS lineage requires a paired static/shared project profile")
    if not lineage.native_tls and paired_profile is not None:
        raise ValueError("the stock lineage does not accept a paired profile")


def verify_lineage(name, lineage, selected, paired, *, dynamic, nm, env):
    require_pair(lineage, paired)
    if paired is not None and (selected.sysroot != paired.sysroot
                               or selected.inputs["builtins"] != paired.inputs["builtins"]):
        raise ValueError("paired static/shared profiles must use the same SDK sysroot and builtins receipt")
    sysroot = selected.sysroot
    static_musl = sdk.sysroot_inputs(sysroot, pie=False)
    shared_musl = sdk.sysroot_inputs(sysroot, pie=True)
    if static_musl["lib/libc.a"] != lineage.libc_a_sha256:
        raise ValueError(f"{name} does not match the pinned static libc.a")
    if any(shared_musl[file] != lineage.libc_so_sha256 for file in ("lib/libc.so", sdk.LOADER_INPUT)):
        raise ValueError(f"{name} does not match the pinned shared libc and loader")

    tls = lineage.native_tls
    if (strong_archive_function(nm, sysroot / "lib/libc.a", TLS_PROVIDER, env) != tls
            or strong_dynamic_function(dynamic_symbols(sysroot / "lib/libc.so", env), TLS_PROVIDER,
                                       defined=True) != tls):
        raise ValueError(f"{name} does not have the selected native libc TLS provider profile")

    static, shared = (paired, selected) if dynamic else (selected, paired)
    for project, parent in ((static, None), (shared, static)):
        if project is None:
            continue
        claims = json.loads(package_file(project.abi_package, "build.json").read_text())
        if claims.get("native_tls_destructors", False) is not tls:
            raise ValueError(f"{name} does not match the selected libc++abi TLS receipt")
        if parent is not None and claims.get("static_abi_sha256") != parent.inputs["libcxxabi"]["library_sha256"]:
            raise ValueError(f"{name} shared libc++abi was not built from the paired static ABI archive")
    if static is not None:
        verify_tls_archive(nm, static.files["libcxxabi"], tls, env)
    if shared is not None:
        symbols = dynamic_symbols(shared.files["libcxxabi"], env)
        if (strong_dynamic_function(symbols, TLS_ENTRY, defined=True) != tls
                or strong_dynamic_function(symbols, TLS_PROVIDER, defined=False) != tls):
            raise ValueError(f"{name} does not match the shared libc++abi TLS forwarding path")
    return shared


def require_symbols(symbols, expected, role):
    for symbol in expected:
        if not any(item.startswith(symbol) if symbol.endswith("(") else item == symbol for item in symbols):
            raise ValueError(f"{role} lacks strong symbol {symbol}")


def strong_text(output):
    return re.findall(r"^[ \t]*[0-9A-Fa-f]+[ \t]+T[ \t]+(.+)$", output, re.MULTILINE)


def strong_imports(output):
    return re.findall(r"^[ \t]*U[ \t]+(.+)$", output, re.MULTILINE)


def require_bridge_imports(output, *, filesystem):
    imports = strong_imports(output)
    require_symbols(imports, (*CV_CLOCK, *ATOMIC_WAIT, "clock_gettime"), "native workload bridge import table")
    if filesystem:
        require_filesystem_symbols(output, defined=False)
    elif any("::__fs::filesystem::" in symbol for symbol in imports):
        raise ValueError("the core dynamic fixture unexpectedly uses filesystem")


def verify_packed(iso, iso_sha256, expected):
    entries, initrd_sha256 = load_release_archive(iso, iso_sha256, DEFAULT_ARCHIVE)
    for path, digest in expected.items():
        if path not in entries or hashlib.sha256(entries[path]).hexdigest() != digest:
            raise ValueError(f"missing or mismatched workload image payload: {path}")
    return {"iso_sha256": iso_sha256.lower(), "archive_sha256": initrd_sha256, "payload_sha256": expected}


def verify(mode, image, bridge, profile, llvm, *, runtime_lineage, paired_profile=None,
           iso=None, iso_sha256=None):
    if mode not in APP_PATHS:
        raise ValueError(f"unknown workload mode: {mode}")
    if runtime_lineage not in LINEAGES:
        raise ValueError(f"unknown workload lineage: {runtime_lineage}")
    lineage = LINEAGES[runtime_lineage]
    require_pair(lineage, paired_profile)
    dynamic = mode.startswith("dynamic")
    filesystem = mode.endswith("filesystem")
    if dynamic != (bridge is not None):
        raise ValueError("supply the versioned bridge only for a dynamic workload")
    if (iso is None) != (iso_sha256 is None):
        raise ValueError("supply both --iso and --iso-sha256 to verify the packed payload")
    env = {**sdk.safe_environment(), "LC_ALL": "C"}
    llvm = llvm.resolve(strict=True)
    tools = llvm_programs(llvm, env)
    profile = profile.resolve(strict=True)
    selected = project_provider(profile, mode, llvm, env)
    paired = None
    if paired_profile is not None:
        paired_profile = paired_profile.resolve(strict=True)
        paired = project_provider(paired_profile, "static-filesystem" if dynamic else "dynamic", llvm, env)
    shared = verify_lineage(runtime_lineage, lineage, selected, paired,
                            dynamic=dynamic, nm=tools["llvm-nm"], env=env)
    provider = selected.files["libcxx"]

    def symbols(path, *, defined, dynamic):
        flags = ["--dynamic"] if dynamic else []
        flags += ["--defined-only", "--extern-only"] if defined else ["--undefined-only"]
        return subprocess.check_output([tools["llvm-nm"], *flags, "--demangle", path],
                                       env=env, text=True)

    image_sha256 = sdk.digest(image)
    result = {"mode": mode, "image_sha256": image_sha256, "project_sha256": sdk.digest(profile),
              "libcxx_sha256": selected.inputs["libcxx"]["library_sha256"], "package_inputs": selected.inputs,
              "runtime_lineage": runtime_lineage, "libc_a_sha256": lineage.libc_a_sha256,
              "libc_and_interpreter_sha256": lineage.libc_so_sha256}
    if paired is not None:
        result["paired_project_sha256"] = sdk.digest(paired_profile)
        result["paired_package_inputs"] = paired.inputs
    expected = {APP_PATHS[mode]: image_sha256, "/system/lib/libc.so": lineage.libc_so_sha256,
                sdk.INTERPRETER: lineage.libc_so_sha256}
    if shared is not None:
        expected.update({f"/system/lib/{soname}": shared.inputs[name]["library_sha256"]
                         for name, soname in DSO_NAMES.items()})
    if dynamic:
        verify_image(image, None, [BRIDGE, *LIBS], env, pie=True)
        verify_image(bridge, BRIDGE, LIBS, env)
        verify_image(provider, LIBCXX_SONAME, LIBS[1:], env)
        bridge_imports = symbols(bridge, defined=False, dynamic=True)
        app_imports = strong_imports(symbols(image, defined=False, dynamic=True))
        require_symbols(app_imports, (*WORKERS, ATOMIC_NOTIFY), "native workload PIE import table")
        require_symbols(strong_text(symbols(bridge, defined=True, dynamic=True)), WORKERS,
                        "native workload bridge export table")
        if "__cxa_thread_atexit" in bridge_imports or any("__cxa_thread_atexit" in s for s in app_imports):
            raise ValueError("this worker fixture must not itself depend on C++ TLS destruction")
        require_bridge_imports(bridge_imports, filesystem=filesystem)
        if filesystem:
            require_filesystem_symbols(symbols(provider, defined=True, dynamic=True), defined=True)
        result["bridge_sha256"] = sdk.digest(bridge)
        expected[f"/system/lib/{BRIDGE}"] = result["bridge_sha256"]
    else:
        sdk.require_profile_image(image, False)
        subprocess.run([sys.executable, ROOT / "tools/check_userspace_elf.py", image],
                       check=True, env=env)
        defined = symbols(image, defined=True, dynamic=False)
        require_symbols(strong_text(defined), (*WORKERS, *CV_CLOCK, *ATOMIC_WAIT, ATOMIC_NOTIFY),
                        "native static workload definition table")
        require_filesystem_symbols(defined, defined=True)
    if iso is not None:
        result["packed"] = verify_packed(iso, iso_sha256, expected)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=APP_PATHS, required=True)
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument("--bridge", type=Path)
    parser.add_argument("--runtime-lineage", choices=LINEAGES, required=True)
    parser.add_argument("--paired-profile", type=Path, help="other static/shared SDK project profile (native TLS family)")
    parser.add_argument("--project-profile", type=Path, required=True, help="generated SDK runtime.json")
    parser.add_argument("--llvm-bin", type=Path, required=True)
    parser.add_argument("--iso", type=Path)
    parser.add_argument("--iso-sha256")
    args = parser.parse_args()
    try:
        print(json.dumps(verify(args.mode, args.image, args.bridge,
                                args.project_profile, args.llvm_bin, runtime_lineage=args.runtime_lineage,
                                paired_profile=args.paired_profile, iso=args.iso, iso_sha256=args.iso_sha256),
                         sort_keys=True))
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
