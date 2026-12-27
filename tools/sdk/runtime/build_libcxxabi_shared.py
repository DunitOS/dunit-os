#!/usr/bin/env python3
"""Link shared libc++abi and a native cross-DSO C++20 exception fixture."""

import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

from build_libcxxabi import (
    ABI, ABI_SYMBOLS, BUILTINS, GUARD_IDENTITY, SOURCE_SHA256, SOURCE_VERSION, TLS_ENTRY, TLS_PROVIDER,
    native_guard_receipt, sdk, strong_archive_function, verified_archive, verify_guard_archive,
)
from prepare_builtins_smoke import readelf_metadata


ROOT = Path(__file__).resolve().parents[3]
ABI_SONAME = "libc++abi.so.1"
UNWIND_SONAME = "libunwind.so.1"
BRIDGE_SONAME = "libdunit_cxxabi_bridge.so.1"
APP = "cpp20_cxxabi_shared"
LIBC = "libc.so"
GUARD_SHARED_LIBC = {
    name: "88f2a0b6834a7ef3edf0d6b604d080e99c0db62befd85d657bd4781bb5b71163"
    for name in ("lib/libc.so", "lib/ld-musl-x86_64.so.1")
}


def verify_dynamic_metadata(headers, soname, needed, *, pie):
    names = re.findall(r"\(SONAME\).*?\[([^]]+)\]", headers)
    depends = re.findall(r"\(NEEDED\).*?\[([^]]+)\]", headers)
    interpreters = re.findall(r"Requesting program interpreter: ([^]]+)", headers)
    has_interp = bool(re.search(r"^\s*INTERP\s", headers, re.MULTILINE))
    if (names != ([soname] if soname else []) or depends != list(needed)
            or has_interp != pie or interpreters != ([sdk.INTERPRETER] if pie else [])):
        raise ValueError(f"{soname or APP} has unexpected SONAME, dependencies or interpreter")
    if (not all(marker in headers for marker in ("GNU_RELRO", "GNU_EH_FRAME", "BIND_NOW"))
            or re.search(r"\((?:RPATH|RUNPATH|TEXTREL)\)|\(FLAGS\).*?\bTEXTREL\b", headers)):
        raise ValueError(f"{soname or APP} needs RELRO, NOW and unwind headers without search path or TEXTREL")


def verify_image(path, soname, needed, env, *, pie=False):
    sdk.require_elf(path, 3)
    if pie:
        sdk.require_profile_image(path, pie=True)
    subprocess.run([sys.executable, ROOT / "tools/check_userspace_elf.py", "--allow-dynamic", path],
                   env=env, check=True)
    headers = readelf_metadata(path, env)
    verify_dynamic_metadata(headers, soname, needed, pie=pie)
    return headers


def package_file(package, relative):
    path = package / relative
    if not path.resolve(strict=True).is_relative_to(package):
        raise ValueError(f"runtime input escapes its package: {path}")
    return path


def verify_unwind(package, inputs, env):
    library = package_file(package, f"lib/{UNWIND_SONAME}")
    actual = json.loads(package_file(package, "build.json").read_text())
    expected = {"target": sdk.TARGET, "llvm_version": SOURCE_VERSION, "source_sha256": SOURCE_SHA256,
                "sysroot_inputs": inputs, "unwind_sha256": sdk.digest(library), "soname": UNWIND_SONAME}
    if not isinstance(actual, dict) or any(actual.get(key) != value for key, value in expected.items()):
        raise ValueError("shared libunwind provenance mismatch")
    verify_image(library, UNWIND_SONAME, [LIBC], env)
    return library


def link_dso(lld, sysroot, output, soname, inputs, env):
    flags = sdk.link_command(lld, sysroot, pie=False, trace=True)
    # Dunit's usual static flags already set W^X, RELRO and eager binding.
    # This link produces an ELF DSO, without any host startup or library search.
    flags.remove("-static")
    return subprocess.check_output(
        [*flags, "--shared", "--no-allow-shlib-undefined", "--eh-frame-hdr",
         "--soname", soname, "-o", output, *inputs],
        cwd=sysroot / "lib", env=env, text=True, stderr=subprocess.STDOUT,
    )


def strong_dynamic_function(metadata, symbol, *, defined):
    rows = [fields for line in metadata.splitlines() if len(fields := line.split()) >= 8
            and fields[0].endswith(":") and fields[7] == symbol]
    if not rows:
        return False
    if len(rows) == 1:
        kind, binding, visibility, section = rows[0][3:7]
        allowed = ("FUNC",) if defined else ("FUNC", "NOTYPE")
        if (kind in allowed and binding == "GLOBAL" and visibility == "DEFAULT"
                and (section != "UND") == defined):
            return True
    raise ValueError(f"unexpected dynamic TLS symbol: {symbol}")


def dynamic_symbols(path, env):
    return subprocess.check_output(["readelf", "--wide", "--dyn-syms", path],
                                   env={**env, "LC_ALL": "C"}, text=True)


def verify_guard_parent(sysroot, llvm_bin, abi_archive, abi_receipt, pie_inputs, libc_symbols, env):
    tools = {name: llvm_bin / name for name in ("llvm-nm", "llvm-ar")}
    expected = native_guard_receipt(sysroot, tools["llvm-nm"], env, allow_static_candidate=False)
    actual = {name: pie_inputs.get(name) for name in GUARD_SHARED_LIBC}
    if expected is None:
        if GUARD_IDENTITY in abi_receipt:
            raise ValueError("shared libc++abi native guard receipt has an unverified static parent")
        if any(actual[name] == sha for name, sha in GUARD_SHARED_LIBC.items()):
            raise ValueError("shared libc++abi native libc/loader needs the exact adapted static parent")
        return None
    if abi_receipt.get(GUARD_IDENTITY) != expected:
        raise ValueError("shared libc++abi native guard receipt does not match the selected static parent")
    if actual != GUARD_SHARED_LIBC:
        raise ValueError("shared libc++abi native guard needs the exact shared libc/loader pair")
    if not strong_dynamic_function(libc_symbols, "gettid", defined=True):
        raise ValueError("shared libc++abi native guard needs the strong libc.so gettid provider")
    verify_guard_archive(tools, abi_archive, env)
    return {**expected, "shared_libc_inputs": actual}


def ensure_symbols(llvm_bin, image, env):
    names = subprocess.check_output(
        [llvm_bin / "llvm-nm", "--defined-only", "--extern-only", "--dynamic", "--format=posix", image],
        env=env, text=True,
    )
    if not ABI_SYMBOLS <= {parts[0] for line in names.splitlines() if (parts := line.split())}:
        raise ValueError("linked libc++abi does not export the native exception entry points")


def build(args):
    sysroot = args.sysroot.resolve(strict=True)
    llvm_bin = args.llvm_bin.resolve(strict=True)
    abi_package = args.libcxxabi_package.resolve(strict=True)
    unwind_package = args.libunwind_package.resolve(strict=True)
    builtins_package = args.builtins_package.resolve(strict=True)
    if args.output.is_symlink() or args.output.exists():
        raise ValueError(f"output directory already exists: {args.output}")
    output = args.output.resolve()
    sdk_root = sysroot.parent
    if (any(output.is_relative_to(path) for path in (sysroot, abi_package, unwind_package, builtins_package))
            or ((sdk_root / "sdk-manifest.json").is_file() and output.is_relative_to(sdk_root))):
        raise ValueError("output must be outside the sysroot, sealed SDK and runtime inputs")

    static_inputs = sdk.sysroot_inputs(sysroot, pie=False)
    pie_inputs = sdk.sysroot_inputs(sysroot, pie=True)
    abi_archive = verified_archive(abi_package, ABI, static_inputs)
    builtins = verified_archive(builtins_package, BUILTINS)
    abi_receipt = json.loads(package_file(abi_package, "build.json").read_text())
    if abi_receipt.get("builtins_sha256") != sdk.digest(builtins):
        raise ValueError("compiler-rt identity does not match the libc++abi producer")
    env = sdk.safe_environment()
    clang, lld = sdk.llvm_tools(llvm_bin, env, exact_token=True)
    native_tls = strong_archive_function(llvm_bin / "llvm-nm", abi_archive, TLS_ENTRY, env)
    claimed_tls = abi_receipt.get("native_tls_destructors", False)
    if type(claimed_tls) is not bool or claimed_tls != native_tls:
        raise ValueError("libc++abi TLS receipt does not match the static ABI archive")
    libc_symbols = dynamic_symbols(sysroot / "lib/libc.so", env)
    if strong_dynamic_function(libc_symbols, TLS_PROVIDER, defined=True) != native_tls:
        raise ValueError("libc++abi TLS wrapper does not match the shared libc provider")
    guard = verify_guard_parent(sysroot, llvm_bin, abi_archive, abi_receipt, pie_inputs, libc_symbols, env)
    unwind = verify_unwind(unwind_package, pie_inputs, env)
    with tempfile.TemporaryDirectory(prefix=".dunit-libcxxabi-shared-", dir=output.parent) as temp:
        scratch = Path(temp)
        result = scratch / "result"
        system = result / "overlay/system/lib"
        app = result / "overlay/app"
        lib = result / "lib"
        for directory in (system, app, lib):
            directory.mkdir(parents=True)
        abi = lib / ABI_SONAME
        bridge = system / BRIDGE_SONAME
        image = app / APP

        abi_trace = link_dso(lld, sysroot, abi, ABI_SONAME,
                             ["--whole-archive", abi_archive, "--no-whole-archive", unwind, builtins, LIBC], env)
        ensure_symbols(llvm_bin, abi, env)
        if native_tls or guard is not None:
            symbols = dynamic_symbols(abi, env)
            if native_tls and (not strong_dynamic_function(symbols, TLS_ENTRY, defined=True)
                    or not strong_dynamic_function(symbols, TLS_PROVIDER, defined=False)):
                raise ValueError("shared libc++abi lacks the native TLS wrapper or strong libc import")
            if guard is not None and not strong_dynamic_function(symbols, "gettid", defined=False):
                raise ValueError("shared libc++abi native guard omitted the strong libc gettid import")
        abi_headers = verify_image(abi, ABI_SONAME, [UNWIND_SONAME, LIBC], env)
        shutil.copyfile(abi, system / ABI_SONAME)
        shutil.copyfile(unwind, system / UNWIND_SONAME)

        objects = []
        compile_traces = []
        tests = ROOT / "userspace/ctests"
        for tag, mode in (("bridge", "-fPIC"), ("main", "-fPIE")):
            source = tests / (f"{APP}_bridge.cpp" if tag == "bridge" else f"{APP}.cpp")
            obj = scratch / f"{tag}.o"
            trace = subprocess.check_output(
                [*sdk.compile_command(clang, sysroot, pie=True, trace=True),
                 "-fexceptions", "-frtti", mode, "-Werror", "-c", source, "-o", obj],
                env=env, text=True, stderr=subprocess.STDOUT,
            )
            compile_traces.append(trace)
            sdk.require_elf(obj, 1)
            objects.append(obj)
        bridge_obj, main_obj = objects
        bridge_trace = link_dso(lld, sysroot, bridge, BRIDGE_SONAME,
                                [bridge_obj, abi, unwind, LIBC], env)
        bridge_headers = verify_image(bridge, BRIDGE_SONAME, [ABI_SONAME, UNWIND_SONAME, LIBC], env)
        app_trace = subprocess.check_output(
            [*sdk.link_command(lld, sysroot, pie=True, trace=True), "--no-allow-shlib-undefined",
             "--eh-frame-hdr", "-o", image, "Scrt1.o", "crti.o", main_obj, bridge, abi, unwind, LIBC, "crtn.o"],
            cwd=sysroot / "lib", env=env, text=True, stderr=subprocess.STDOUT,
        )
        app_headers = verify_image(image, None, [BRIDGE_SONAME, ABI_SONAME, UNWIND_SONAME, LIBC],
                                   env, pie=True)
        shutil.copyfile(package_file(abi_package, "LICENSE.TXT"), result / "LICENSE.TXT")
        (result / "smoke-link.log").write_text(
            "".join([*compile_traces, abi_trace, abi_headers, bridge_trace, bridge_headers, app_trace, app_headers])
        )
        receipt = {"target": sdk.TARGET, "llvm_version": SOURCE_VERSION, "source_sha256": SOURCE_SHA256,
                   "static_abi_sha256": sdk.digest(abi_archive), "abi_sha256": sdk.digest(abi),
                   "builtins_sha256": sdk.digest(builtins), "unwind_sha256": sdk.digest(unwind),
                   "bridge_sha256": sdk.digest(bridge), "smoke_sha256": sdk.digest(image),
                   "soname": ABI_SONAME, "sysroot_inputs": pie_inputs}
        if native_tls:
            receipt["native_tls_destructors"] = True
        if guard is not None:
            receipt[GUARD_IDENTITY] = guard
        (result / "build.json").write_text(json.dumps(receipt, sort_keys=True, indent=2) + "\n")
        result.rename(output)
    print(f"[CXXABI-DSO] {ABI_SONAME}: sha256={receipt['abi_sha256']}")
    print(f"[CXXABI-DSO] {BRIDGE_SONAME}: sha256={receipt['bridge_sha256']}")
    print(f"[CXXABI-DSO] {APP}: sha256={receipt['smoke_sha256']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sysroot", type=Path, required=True)
    parser.add_argument("--llvm-bin", type=Path, required=True)
    parser.add_argument("--libcxxabi-package", type=Path, required=True, help="published static PIC recipe output")
    parser.add_argument("--libunwind-package", type=Path, required=True, help="native shared LLVM libunwind package")
    parser.add_argument("--builtins-package", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True, help="new directory outside input packages")
    args = parser.parse_args()
    try:
        build(args)
    except subprocess.CalledProcessError as error:
        parser.error(error.stdout or str(error))
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
