#!/usr/bin/env python3
"""Stage exact native musl/libc++ TLS destructor fixtures; run only in Dunit."""

import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

from build_compiler_rt import llvm_programs
from build_libcxx import BUILTINS, LIBCXX, LIBCXXABI, LIBUNWIND, load_package
from build_libcxx_shared import LIBCXX_SONAME
from build_libcxxabi import TLS_ENTRY, TLS_PROVIDER, strong_archive_function, verify_tls_archive
from build_libcxxabi_shared import dynamic_symbols, link_dso, strong_dynamic_function, verify_image
from build_libunwind import ROOT, sdk
from prepare_cxx_dso_lifecycle import ABI, LIBC, UNWIND, package_file
from prepare_libcxx_threads import validated_headers
from prepare_runtime_posix import run_trace, stage_shared
from static_libcxx_smoke import runtime_parser


FIXTURE = ROOT / "tests/fixtures/cpp20-native-tls"
DSO = "libdunit_native_cxx_tls.so.1"
APP = "cpp20_native_tls"
MARKERS = ROOT / "tools/cpp20_native_tls_markers.json"
DSO_ENTRY = "dunit_tls_fixture_touch"


def require_tls_extent(headers):
    rows = re.findall(r"^\s*TLS\s+(?:0x[\da-f]+\s+){4}(0x[\da-f]+)\s+", headers,
                      flags=re.MULTILINE | re.IGNORECASE)
    if len(rows) != 1 or int(rows[0], 16) == 0:
        raise ValueError("the fixture must contain one nonempty PT_TLS segment")


def require_static_link(trace, abi):
    required = (rf"{re.escape(str(abi))}\(cxa_thread_atexit\.cpp\.(?:o|obj)\)",
                r"libc\.a\(cxa_thread_atexit\.(?:o|lo)\)")
    if any(not re.search(rf"^{entry}$", trace, re.MULTILINE) for entry in required):
        raise ValueError("the static TLS fixture did not select both pinned provider members")


def require_claim(package):
    receipt = json.loads(package_file(package, "build.json").read_text())
    if not isinstance(receipt, dict) or receipt.get("native_tls_destructors") is not True:
        raise ValueError("native TLS provider is not claimed by libc++abi")


def stage_native_libc(sysroot, system, inputs):
    for filename in (LIBC, Path(sdk.LOADER_INPUT).name):
        target = system / filename
        if target.exists() or target.is_symlink():
            raise ValueError(f"refusing to replace staged runtime: {target}")
        source = package_file(sysroot, f"lib/{filename}")
        shutil.copyfile(source, target)
        if sdk.digest(target) != inputs[f"lib/{filename}"]:
            raise ValueError(f"native libc/loader moved during staging: {source}")


def compile_object(clang, sysroot, resource, source, output, env, *, pie, pic=False, headers=None):
    command = sdk.compile_command(clang, sysroot, pie=pie, trace=True)
    if pic:
        command[command.index("-fPIE")] = "-fPIC"
    if headers:
        # libc++ owns the C compatibility wrappers, which use include_next
        # to reach the isolated target libc rather than the host headers.
        insert = command.index("-isystem")
        command[insert:insert] = ("-isystem", headers)
    trace = run_trace([*command, "-isystem", resource, "-Werror", "-pthread", "-D_GNU_SOURCE",
                       "-fasynchronous-unwind-tables", "-fvisibility=hidden",
                       "-c", source, "-o", output], env)
    sdk.require_elf(output, 1)
    return trace


def prepare(sysroot, llvm_bin, static, shared, output):
    sysroot, llvm_bin = (p.resolve(strict=True) for p in (sysroot, llvm_bin))
    static, shared = (tuple(p.resolve(strict=True) for p in paths) for paths in (static, shared))
    if output.exists() or output.is_symlink():
        raise ValueError(f"output directory already exists: {output}")
    output = output.resolve()
    if any(output.is_relative_to(folder) for folder in (sysroot, llvm_bin, *static, *shared)):
        raise ValueError("output must be outside read-only SDK, LLVM and runtime inputs")

    static_inputs, pie_inputs = (sdk.sysroot_inputs(sysroot, pie) for pie in (False, True))
    env = {**sdk.safe_environment(), "LC_ALL": "C"}
    tools = llvm_programs(llvm_bin, env)
    clang, lld = sdk.llvm_tools(llvm_bin, env, exact_token=True)
    nm = tools["llvm-nm"]
    resource = Path(run_trace([clang, "--no-default-config", "-print-resource-dir"], env).strip())
    if not (resource / "include/stddef.h").is_file():
        raise ValueError("missing pinned compiler resource headers")
    resource /= "include"

    builtins, builtins_hash = load_package(static[0], BUILTINS)
    unwind, unwind_hash = load_package(static[1], LIBUNWIND, sysroot_inputs=static_inputs)
    abi, abi_hash = load_package(static[2], LIBCXXABI, sysroot_inputs=static_inputs,
                                 unwind_sha256=unwind_hash, builtins_sha256=builtins_hash)
    static_cxx, cxx_hash = load_package(static[3], f"lib/{LIBCXX}", sysroot_inputs=static_inputs,
                                        cxxabi_sha256=abi_hash, unwind_sha256=unwind_hash,
                                        builtins_sha256=builtins_hash)
    static_headers = validated_headers(static[3])
    require_claim(static[2])
    require_claim(shared[1])
    verify_tls_archive(nm, abi, True, env)
    if not (strong_archive_function(nm, sysroot / "lib/libc.a", TLS_PROVIDER, env)
            and strong_dynamic_function(dynamic_symbols(sysroot / "lib/libc.so", env),
                                        TLS_PROVIDER, defined=True)):
        raise ValueError("both static and dynamic native libc must implement C++ TLS destruction")

    with tempfile.TemporaryDirectory(prefix=".dunit-native-tls-", dir=output.parent) as temp:
        scratch = Path(temp)
        result = scratch / "result"
        app = result / "overlay/app"
        app.mkdir(parents=True)
        shared_headers, shared_inputs = stage_shared(shared, sysroot, result, env)
        if shared_inputs["builtins_sha256"] != builtins_hash:
            raise ValueError("static and dynamic compiler-rt builtins provenance differs")
        system = result / "overlay/system/lib"
        stage_native_libc(sysroot, system, pie_inputs)
        abi_symbols = dynamic_symbols(system / ABI, env)
        if not (strong_dynamic_function(abi_symbols, TLS_ENTRY, defined=True)
                and strong_dynamic_function(abi_symbols, TLS_PROVIDER, defined=False)):
            raise ValueError("the shared ABI has no strong native TLS forwarding path")

        outputs = {}
        for mode, headers in (("static", static_headers), ("pie", shared_headers)):
            pie = mode == "pie"
            main, tls = scratch / f"{mode}-main.o", scratch / f"{mode}-tls.o"
            logs = [
                compile_object(clang, sysroot, resource, FIXTURE / "main.cpp", main, env,
                               pie=pie, headers=headers),
                compile_object(clang, sysroot, resource, FIXTURE / "tls.cpp", tls, env,
                               pie=pie, pic=pie),
            ]
            if not strong_archive_function(nm, tls, DSO_ENTRY, env):
                raise ValueError("fixture does not define the TLS accessor")
            fixture = app / f"{APP}_{mode}"
            start, libc = sdk.startup(pie)
            flags = [*sdk.link_command(lld, sysroot, pie=pie, trace=True), "--eh-frame-hdr",
                     "-o", fixture, start, "crti.o", main]
            if pie:
                dso = system / DSO
                logs.append(link_dso(lld, sysroot, dso, DSO,
                                     [tls, system / ABI, system / UNWIND, LIBC], env))
                logs.append(verify_image(dso, DSO, [ABI, UNWIND, LIBC], env))
                require_tls_extent(logs[-1])
                symbols = dynamic_symbols(dso, env)
                if not (strong_dynamic_function(symbols, DSO_ENTRY, defined=True)
                        and strong_dynamic_function(symbols, TLS_ENTRY, defined=False)):
                    raise ValueError("resident DSO does not actually call the native TLS wrapper")
                paths = [dso, *(system / name for name in (LIBCXX_SONAME, ABI, UNWIND))]
                logs.append(run_trace([*flags, "--no-allow-shlib-undefined", *paths, libc, "crtn.o"],
                                      env, cwd=sysroot / "lib"))
                logs.append(verify_image(fixture, None, [DSO, LIBCXX_SONAME, ABI, UNWIND, LIBC], env, pie=True))
            else:
                logs.append(run_trace([*flags, tls, static_cxx, abi, unwind, builtins, libc, "crtn.o"],
                                      env, cwd=sysroot / "lib"))
                require_static_link(logs[-1], abi)
                sdk.require_profile_image(fixture, False)
                subprocess.run([sys.executable, ROOT / "tools/check_userspace_elf.py", fixture],
                               check=True, env=env)
                logs.append(run_trace(["readelf", "--wide", "-l", "-d", fixture], env))
                require_tls_extent(logs[-1])
            (result / f"{mode}.log").write_text("".join(logs))
            outputs[fixture.name] = sdk.digest(fixture)

        receipt = {"target": sdk.TARGET, "llvm_version": sdk.LLVM_VERSION,
                   "static_sysroot": static_inputs, "pie_sysroot": pie_inputs,
                   "static_inputs": {BUILTINS: builtins_hash, LIBUNWIND: unwind_hash,
                                     LIBCXXABI: abi_hash, LIBCXX: cxx_hash},
                   "shared_inputs": shared_inputs, "fixtures": outputs,
                   DSO: sdk.digest(system / DSO), "markers_sha256": sdk.digest(MARKERS)}
        (result / "build.json").write_text(json.dumps(receipt, sort_keys=True, indent=2) + "\n")
        result.rename(output)
    print(f"[CPP20-NATIVE-TLS] native overlay and receipt: {output}")


def main():
    parser = runtime_parser(__doc__)
    for runtime in ("unwind", "abi", "cxx"):
        parser.add_argument(f"--shared-{runtime}-package", type=Path, required=True)
    args = parser.parse_args()
    try:
        prepare(args.sysroot, args.llvm_bin,
                (args.builtins_package, args.unwind_package, args.cxxabi_package, args.libcxx_package),
                (args.shared_unwind_package, args.shared_abi_package, args.shared_cxx_package), args.output)
    except subprocess.CalledProcessError as error:
        parser.error(error.stdout or str(error))
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
