#!/usr/bin/env python3
"""Build a narrow native libc++.so.1 and a cross-DSO C++20 library fixture."""

import argparse
import json
import re
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile

from build_compiler_rt import ARCHIVE as BUILTINS, llvm_programs, require_probe_paths, sdk
from build_libcxx import SOURCE_ROOT, SOURCE_SHA256, SOURCE_VERSION, extract_source
from build_libcxxabi import verified_archive
from build_libcxxabi_shared import ABI_SONAME, LIBC, UNWIND_SONAME, link_dso, package_file, verify_image, verify_unwind


ROOT = Path(__file__).resolve().parents[3]
FIXTURE = ROOT / "tests/fixtures/cpp20-libcxx-shared"
LIBCXX_SONAME = "libc++.so.1"
BRIDGE_SONAME = "libdunit_libcxx_bridge.so.1"
APP = "cpp20_libcxx_shared"
OPTIONAL_FILESYSTEM_SOURCES = {"directory_entry.cpp", "directory_iterator.cpp", "operations.cpp"}
FILESYSTEM_FUNCTIONS = (
    "__create_directory(", "__file_size(", "__rename(", "__remove(",
    "directory_iterator::directory_iterator(",
)
FILESYSTEM_NAMESPACE = "std::__1::__fs::filesystem::"


def shared_objects(manifest, build, sysroot, *, filesystem=False):
    commands = json.loads(manifest.read_text())
    required = {f"--target={sdk.TARGET}", f"--sysroot={sysroot}", "--no-default-config",
                "-fPIC", "-nostdinc", "-march=x86-64"}
    object_root = build / "libcxx/src/CMakeFiles/cxx_shared.dir"
    objects = []
    sources = set()
    filesystem_sources = []
    for entry in commands:
        output = Path(entry.get("output", ""))
        if "cxx_shared.dir" not in output.parts:
            continue
        path = (build / output).resolve()
        args = shlex.split(entry["command"])
        include = any(flag == "-isystem" and value == str(sysroot / "include")
                      for flag, value in zip(args, args[1:]))
        if (not path.is_relative_to(object_root) or path.suffix not in (".o", ".obj")
                or not required <= set(args) or not include):
            raise ValueError(f"libc++ shared compile is not an isolated native PIC object: {output}")
        objects.append(path)
        source = Path(entry["file"])
        sources.add(source.name)
        if source.name in OPTIONAL_FILESYSTEM_SOURCES:
            if source.parent.name != "filesystem" or path.parent.name != "filesystem":
                raise ValueError(f"libc++ filesystem source is not an upstream PIC object: {source}")
            filesystem_sources.append(source.name)
    if len(set(objects)) != len(objects) or not {"string.cpp", "charconv.cpp", "vector.cpp", "algorithm.cpp"} <= sources:
        raise ValueError("upstream libc++ shared object inventory is incomplete or ambiguous")
    expected_fs = OPTIONAL_FILESYSTEM_SOURCES if filesystem else set()
    if set(filesystem_sources) != expected_fs or len(filesystem_sources) != len(expected_fs):
        raise ValueError("the shared libc++ filesystem object inventory does not match the requested mode")
    return objects


def require_filesystem_symbols(output, *, defined):
    # llvm-nm's defined text symbols have a hexadecimal address; ordinary
    # dynamic imports have a strong U, not a weak reference or a POSIX stub.
    kind = r"[0-9A-Fa-f]+[ \t]+T" if defined else "U"
    pattern = rf"^[ \t]*{kind}[ \t]+(.+)$"
    symbols = re.findall(pattern, output, re.MULTILINE)
    for name in FILESYSTEM_FUNCTIONS:
        if not any(symbol.startswith(FILESYSTEM_NAMESPACE + name) for symbol in symbols):
            action = "export" if defined else "import"
            raise ValueError(f"expected a strong native ELF filesystem {action}: {name}")


def compile_shared_objects(tree, build, sysroot, resource, tools, env, jobs, *, filesystem=False):
    # Configure the actual upstream shared target: the static bootstrap
    # archive is not PIC. Compile its object outputs with Ninja, then link
    # those exact objects against the already qualified native DSO inputs.
    paths = (f"-ffile-prefix-map={tree.parent}=/dunit/libcxx-shared-build",
             f"-ffile-prefix-map={sysroot}=/dunit/sysroot",
             f"-ffile-prefix-map={resource}=/dunit/clang-resource")
    flags = shlex.join(("--no-default-config", "-nostdinc", "-isystem", str(sysroot / "include"),
                        "-isystem", str(resource / "include"), "-march=x86-64", "-D_GNU_SOURCE",
                        "-fasynchronous-unwind-tables", *paths))
    config = {
        "CMAKE_BUILD_TYPE": "Release",
        "CMAKE_SYSTEM_NAME": "Linux",  # POSIX CMake rules; the compiler target remains Dunit.
        "CMAKE_SYSTEM_PROCESSOR": "x86_64",
        "CMAKE_SYSROOT": sysroot,
        "CMAKE_TRY_COMPILE_TARGET_TYPE": "STATIC_LIBRARY",
        "CMAKE_POSITION_INDEPENDENT_CODE": "ON",
        "CMAKE_EXPORT_COMPILE_COMMANDS": "ON",
        "CMAKE_C_COMPILER": tools["clang"],
        "CMAKE_CXX_COMPILER": tools["clang++"],
        "CMAKE_ASM_COMPILER": tools["clang"],
        "CMAKE_AR": tools["llvm-ar"],
        "CMAKE_NM": tools["llvm-nm"],
        "CMAKE_RANLIB": tools["llvm-ranlib"],
        "LLVM_DEFAULT_TARGET_TRIPLE": sdk.TARGET,
        "LLVM_ENABLE_RUNTIMES": "libunwind;libcxxabi;libcxx",
        "LLVM_INCLUDE_TESTS": "OFF",
        "LLVM_INCLUDE_DOCS": "OFF",
        "LIBCXX_ENABLE_STATIC": "OFF",
        "LIBCXX_ENABLE_ABI_LINKER_SCRIPT": "OFF",
        "LIBCXX_STATICALLY_LINK_ABI_IN_SHARED_LIBRARY": "OFF",
        "LIBCXXABI_USE_LLVM_UNWINDER": "ON",
        "LIBCXXABI_ENABLE_STATIC_UNWINDER": "OFF",
        "LIBCXXABI_HAS_CXA_THREAD_ATEXIT_IMPL": "OFF",
        "LIBCXX_HAS_MUSL_LIBC": "ON",
        "LIBCXX_HAS_PTHREAD_API": "ON",
        "LIBCXXABI_HAS_PTHREAD_API": "ON",
        "LIBCXX_ENABLE_LOCALIZATION": "OFF",
        "LIBCXX_ENABLE_WIDE_CHARACTERS": "OFF",
        "LIBCXX_ENABLE_FILESYSTEM": "ON" if filesystem else "OFF",
        "LIBCXX_ENABLE_TIME_ZONE_DATABASE": "OFF",
        "LIBCXX_ENABLE_RANDOM_DEVICE": "OFF",
        "LIBCXX_INSTALL_MODULES": "OFF",
        "LIBCXX_HAS_PTHREAD_LIB": "OFF",
        "LIBCXX_HAS_RT_LIB": "OFF",
        "LIBCXX_HAS_ATOMIC_LIB": "OFF",
        "LIBCXXABI_HAS_PTHREAD_LIB": "OFF",
        "LIBUNWIND_HAS_DL_LIB": "OFF",
        "LIBUNWIND_HAS_PTHREAD_LIB": "OFF",
    }
    for language in ("C", "CXX", "ASM"):
        config.update({f"CMAKE_{language}_COMPILER_TARGET": sdk.TARGET, f"CMAKE_{language}_FLAGS": flags})
    for runtime in ("LIBUNWIND", "LIBCXXABI", "LIBCXX"):
        config.update({f"{runtime}_ENABLE_SHARED": "ON", f"{runtime}_USE_COMPILER_RT": "ON",
                       f"{runtime}_INCLUDE_TESTS": "OFF"})
    subprocess.run(["cmake", "-S", tree / "runtimes", "-B", build, "-G", "Ninja",
                    *(f"-D{key}={value}" for key, value in config.items())], env=env, check=True)
    objects = shared_objects(build / "compile_commands.json", build, sysroot, filesystem=filesystem)
    subprocess.run(["ninja", "-C", build, "-j", str(jobs), *(p.relative_to(build) for p in objects)],
                   env=env, check=True)
    headers = build / "include/c++/v1"
    config_site = set((headers / "__config_site").read_text().splitlines())
    if not {"#define _LIBCPP_ABI_VERSION 1", "#define _LIBCPP_HAS_MUSL_LIBC 1"} <= config_site:
        raise ValueError("generated libc++ headers do not describe the native musl ABI v1 profile")
    if f"#define _LIBCPP_HAS_FILESYSTEM {int(filesystem)}" not in config_site:
        raise ValueError("generated shared libc++ headers do not match the selected filesystem mode")
    return objects, headers


def verify_abi(package, pie_inputs, unwind, builtins, env):
    library = package_file(package, f"lib/{ABI_SONAME}")
    actual = json.loads(package_file(package, "build.json").read_text())
    expected = {"target": sdk.TARGET, "llvm_version": SOURCE_VERSION, "source_sha256": SOURCE_SHA256,
                "sysroot_inputs": pie_inputs, "abi_sha256": sdk.digest(library), "soname": ABI_SONAME,
                "builtins_sha256": sdk.digest(builtins), "unwind_sha256": sdk.digest(unwind)}
    if not isinstance(actual, dict) or any(actual.get(key) != value for key, value in expected.items()):
        raise ValueError("shared libc++abi provenance mismatch")
    verify_image(library, ABI_SONAME, [UNWIND_SONAME, LIBC], env)
    return library



def require_bridge_imports(output):
    # DT_NEEDED alone does not prove a regular object actually calls libc++.
    # Require the out-of-line floating conversion and string mutation used by
    # the fixture, rather than only allowing inline template code.
    if ("std::__1::to_chars(char*, char*, double," not in output
            or not any("std::__1::basic_string<" in line and ">::append(" in line
                       for line in output.splitlines())):
        raise ValueError("the STL bridge must import shared floating charconv and string append")

def smoke(result, scratch, sysroot, resource, headers, llvm_nm, clang, lld, library, abi, unwind, env):
    names = [LIBCXX_SONAME, ABI_SONAME, UNWIND_SONAME, LIBC]
    libs = [library, abi, unwind, LIBC]
    system = result / "overlay/system/lib"
    bridge = system / BRIDGE_SONAME
    image = result / "overlay/app" / APP
    image.parent.mkdir(parents=True)
    trace = []
    objects = []
    for name, mode in (("bridge", "-fPIC"), ("main", "-fPIE")):
        obj = scratch / f"{name}.o"
        trace.append(subprocess.check_output(
            [*sdk.compile_command(clang, sysroot, pie=True, trace=True),
             "-I", headers, "-isystem", resource / "include", "-fexceptions", "-frtti",
             "-fasynchronous-unwind-tables", mode, "-Werror", "-c", FIXTURE / f"{name}.cpp", "-o", obj],
            env=env, text=True, stderr=subprocess.STDOUT,
        ))
        sdk.require_elf(obj, 1)
        objects.append(obj)
    bridge_obj, main_obj = objects
    trace.append(link_dso(lld, sysroot, bridge, BRIDGE_SONAME, [bridge_obj, *libs], env))
    trace.append(verify_image(bridge, BRIDGE_SONAME, names, env))
    imports = subprocess.check_output(
        [llvm_nm, "--dynamic", "--undefined-only", "--demangle", bridge], env=env, text=True,
    )
    require_bridge_imports(imports)
    trace.append(imports)
    trace.append(subprocess.check_output(
        [*sdk.link_command(lld, sysroot, pie=True, trace=True), "--no-allow-shlib-undefined",
         "--eh-frame-hdr", "-o", image, "Scrt1.o", "crti.o", main_obj, bridge, *libs, "crtn.o"],
        cwd=sysroot / "lib", env=env, text=True, stderr=subprocess.STDOUT,
    ))
    trace.append(verify_image(image, None, [BRIDGE_SONAME, *names], env, pie=True))
    (result / "smoke-link.log").write_text("".join(trace))
    return bridge, image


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
    if (any(output.is_relative_to(p) for p in (sysroot, abi_package, unwind_package, builtins_package))
            or ((sdk_root / "sdk-manifest.json").is_file() and output.is_relative_to(sdk_root))):
        raise ValueError("output must be outside the sysroot, sealed SDK and runtime inputs")
    require_probe_paths(sysroot, llvm_bin)
    inputs = sdk.sysroot_inputs(sysroot, pie=True)
    builtins = verified_archive(builtins_package, BUILTINS)
    env = sdk.safe_environment()
    for name in ("CC", "CXX", "ASM", "CFLAGS", "CPPFLAGS", "CXXFLAGS", "ASMFLAGS",
                 "LDFLAGS", "CMAKE_TOOLCHAIN_FILE", "CMAKE_GENERATOR", "CMAKE_PREFIX_PATH"):
        env.pop(name, None)
    tools = llvm_programs(llvm_bin, env)
    clang, lld = sdk.llvm_tools(llvm_bin, env, exact_token=True)
    resource = Path(subprocess.check_output(
        [clang, "--no-default-config", "-print-resource-dir"], env=env, text=True,
    ).strip()).resolve(strict=True)
    require_probe_paths(resource)
    if not (resource / "include/stddef.h").is_file():
        raise ValueError(f"missing compiler resource headers under {resource}")
    unwind = verify_unwind(unwind_package, inputs, env)
    abi = verify_abi(abi_package, inputs, unwind, builtins, env)
    with (tempfile.TemporaryDirectory(prefix=".dunit-libcxx-shared-build-") as build_temp,
          tempfile.TemporaryDirectory(prefix=".dunit-libcxx-shared-output-", dir=output.parent) as out_temp):
        scratch = Path(build_temp).resolve()
        require_probe_paths(scratch)
        tree = extract_source(args.source_archive, scratch)
        objects, headers = compile_shared_objects(
            tree, scratch / "build", sysroot, resource, tools, env, args.jobs, filesystem=args.filesystem,
        )
        result = Path(out_temp) / "result"
        system = result / "overlay/system/lib"
        system.mkdir(parents=True)
        (result / "lib").mkdir()
        library = result / "lib" / LIBCXX_SONAME
        trace = link_dso(lld, sysroot, library, LIBCXX_SONAME, [*objects, abi, unwind, builtins, LIBC], env)
        metadata = verify_image(library, LIBCXX_SONAME, [ABI_SONAME, UNWIND_SONAME, LIBC], env)
        (result / "lib-link.log").write_text(trace + metadata)
        if args.filesystem:
            symbols = subprocess.check_output(
                [tools["llvm-nm"], "--dynamic", "--defined-only", "--extern-only", "--demangle", library],
                env=env, text=True,
            )
            require_filesystem_symbols(symbols, defined=True)
            (result / "filesystem-exports.log").write_text(symbols)
        for runtime in (library, abi, unwind):
            shutil.copyfile(runtime, system / runtime.name)
        bridge, image = smoke(result, scratch, sysroot, resource, headers, tools["llvm-nm"], clang, lld,
                              library, abi, unwind, env)
        shutil.copytree(headers, result / "include/c++/v1")
        shutil.copyfile(tree / "libcxx/LICENSE.TXT", result / "LICENSE.TXT")
        receipt = {"target": sdk.TARGET, "llvm_version": SOURCE_VERSION, "source_sha256": SOURCE_SHA256,
                   "sysroot_inputs": inputs, "builtins_sha256": sdk.digest(builtins),
                   "unwind_sha256": sdk.digest(unwind), "cxxabi_sha256": sdk.digest(abi),
                   "libcxx_sha256": sdk.digest(library), "bridge_sha256": sdk.digest(bridge),
                   "smoke_sha256": sdk.digest(image), "pic_objects": len(objects), "soname": LIBCXX_SONAME}
        if args.filesystem:
            receipt.update(filesystem=True, profile="shared libc++ for Dunit musl filesystem bootstrap")
        (result / "build.json").write_text(json.dumps(receipt, sort_keys=True, indent=2) + "\n")
        result.rename(output)
    print(f"[LIBCXX-DSO] {LIBCXX_SONAME}: sha256={receipt['libcxx_sha256']}")
    print(f"[LIBCXX-DSO] {BRIDGE_SONAME}: sha256={receipt['bridge_sha256']}")
    print(f"[LIBCXX-DSO] {APP}: sha256={receipt['smoke_sha256']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-archive", required=True, type=Path,
                        help=f"official {SOURCE_ROOT}.tar.xz release asset")
    parser.add_argument("--sysroot", type=Path, required=True)
    parser.add_argument("--llvm-bin", type=Path, required=True)
    parser.add_argument("--libcxxabi-package", type=Path, required=True, help="native shared LLVM libc++abi package")
    parser.add_argument("--libunwind-package", type=Path, required=True, help="native shared LLVM libunwind package")
    parser.add_argument("--builtins-package", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True, help="new directory outside input packages")
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--filesystem", action="store_true",
                        help="build a separate opt-in shared libc++ filesystem package")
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
