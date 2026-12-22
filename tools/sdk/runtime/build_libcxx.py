#!/usr/bin/env python3
"""Build a narrow static LLVM libc++ package and native STL smoke fixture."""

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

from build_compiler_rt import ARCHIVE as BUILTINS, SOURCE_ROOT, SOURCE_SHA256, SOURCE_VERSION
from build_compiler_rt import llvm_programs, sdk


ROOT = Path(__file__).resolve().parents[3]
FIXTURE = ROOT / "tests/fixtures/cpp20-libcxx/standard_library.cpp"
FILESYSTEM_FIXTURE = ROOT / "tests/fixtures/cpp20-libcxx-filesystem/filesystem.cpp"
FILESYSTEM_OBJECTS = {"directory_iterator.cpp", "operations.cpp", "path.cpp"}
SOURCE_TREES = ("cmake", "llvm/cmake", "runtimes", "third-party",
                "libc", "libcxx", "libcxxabi", "libunwind")
LIBCXX = "libc++.a"
LIBCXXABI = "lib/libc++abi.a"
LIBUNWIND = "lib/libunwind.a"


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


def load_package(directory, relative_archive, **identity):
    directory = directory.resolve(strict=True)
    library = (directory / relative_archive).resolve(strict=True)
    receipt_file = directory / "build.json"
    if not library.is_relative_to(directory):
        raise ValueError(f"archive escapes its runtime package: {library}")
    if not receipt_file.resolve(strict=True).is_relative_to(directory):
        raise ValueError(f"runtime receipt escapes its package: {receipt_file}")
    expected = {"target": sdk.TARGET, "llvm_version": SOURCE_VERSION,
                "source_sha256": SOURCE_SHA256, "archive_sha256": sdk.digest(library),
                **identity}
    receipt = json.loads(receipt_file.read_text())
    if not isinstance(receipt, dict) or any(receipt.get(k) != v for k, v in expected.items()):
        raise ValueError(f"runtime package identity mismatch: {directory}")
    sdk.require_archive(library)
    return library, expected["archive_sha256"]


def audit_compiles(manifest, sysroot, *, filesystem=False):
    commands = json.loads(manifest.read_text())
    selected = [cmd for cmd in commands if "cxx_static.dir" in cmd.get("output", "")]
    required = {f"--target={sdk.TARGET}", f"--sysroot={sysroot}", "-nostdinc", "--no-default-config",
                "-march=x86-64"}
    if not selected or any(not required <= set(shlex.split(cmd["command"])) for cmd in selected):
        raise ValueError("libc++ native target compile audit failed")
    sources = {Path(cmd["file"]).name for cmd in selected}
    if not {"string.cpp", "charconv.cpp", "vector.cpp", "algorithm.cpp"} <= sources:
        raise ValueError("libc++ archive build omitted required standard-library sources")
    if filesystem and not FILESYSTEM_OBJECTS <= sources:
        raise ValueError("libc++ filesystem archive omitted required filesystem sources")
    return len(selected)


def build_archive(tree, scratch, sysroot, resource, tools, env, jobs, *, filesystem=False):
    # LLVM libc's shared source utilities are used by libc++ charconv.
    # Do not enable LLVM libc itself: headers/ABI/linkage are Dunit musl.
    paths = (f"-ffile-prefix-map={scratch}=/dunit/libcxx-build",
             f"-ffile-prefix-map={sysroot}=/dunit/sysroot",
             f"-ffile-prefix-map={resource}=/dunit/clang-resource")
    flags = ("--no-default-config", "-march=x86-64", "-nostdinc",
             "-isystem", str(sysroot / "include"), "-isystem", str(resource / "include"),
             "-D_GNU_SOURCE", "-fasynchronous-unwind-tables", *paths)
    config = {
        "CMAKE_BUILD_TYPE": "Release",
        "CMAKE_SYSTEM_NAME": "Generic",
        "CMAKE_SYSTEM_PROCESSOR": "x86_64",
        "CMAKE_SYSROOT": sysroot,
        "CMAKE_C_COMPILER": tools["clang"],
        "CMAKE_CXX_COMPILER": tools["clang++"],
        "CMAKE_ASM_COMPILER": tools["clang"],
        "CMAKE_AR": tools["llvm-ar"],
        "CMAKE_NM": tools["llvm-nm"],
        "CMAKE_RANLIB": tools["llvm-ranlib"],
        "CMAKE_C_COMPILER_TARGET": sdk.TARGET,
        "CMAKE_CXX_COMPILER_TARGET": sdk.TARGET,
        "CMAKE_ASM_COMPILER_TARGET": sdk.TARGET,
        "CMAKE_C_FLAGS": shlex.join((*flags, "-fno-stack-protector")),
        "CMAKE_CXX_FLAGS": shlex.join((*flags, "-fno-stack-protector")),
        "CMAKE_ASM_FLAGS": shlex.join(flags),
        "CMAKE_TRY_COMPILE_TARGET_TYPE": "STATIC_LIBRARY",
        "CMAKE_EXPORT_COMPILE_COMMANDS": "ON",
        "LLVM_DEFAULT_TARGET_TRIPLE": sdk.TARGET,
        "LLVM_ENABLE_RUNTIMES": "libunwind;libcxxabi;libcxx",
        "LLVM_INCLUDE_TESTS": "OFF",
        "LLVM_INCLUDE_DOCS": "OFF",
        "LIBCXX_ENABLE_STATIC": "ON",
        "LIBCXX_ENABLE_SHARED": "OFF",
        "LIBCXX_USE_COMPILER_RT": "ON",
        "LIBCXX_HAS_MUSL_LIBC": "ON",
        "LIBCXX_HAS_PTHREAD_API": "ON",
        "LIBCXX_ENABLE_LOCALIZATION": "OFF",
        "LIBCXX_ENABLE_WIDE_CHARACTERS": "OFF",
        "LIBCXX_ENABLE_FILESYSTEM": "ON" if filesystem else "OFF",
        "LIBCXX_ENABLE_TIME_ZONE_DATABASE": "OFF",
        "LIBCXX_ENABLE_RANDOM_DEVICE": "OFF",
        "LIBCXX_INSTALL_MODULES": "OFF",
        "LIBCXX_HAS_PTHREAD_LIB": "OFF",
        "LIBCXX_HAS_RT_LIB": "OFF",
        "LIBCXX_HAS_ATOMIC_LIB": "OFF",
        "LIBCXXABI_ENABLE_STATIC": "ON",
        "LIBCXXABI_ENABLE_SHARED": "OFF",
        "LIBCXXABI_HAS_PTHREAD_API": "ON",
        "LIBCXXABI_USE_COMPILER_RT": "ON",
        "LIBCXXABI_HAS_CXA_THREAD_ATEXIT_IMPL": "OFF",
        "LIBCXXABI_HAS_PTHREAD_LIB": "OFF",
        "LIBUNWIND_ENABLE_STATIC": "ON",
        "LIBUNWIND_ENABLE_SHARED": "OFF",
        "LIBUNWIND_USE_COMPILER_RT": "ON",
        "LIBUNWIND_HAS_DL_LIB": "OFF",
        "LIBUNWIND_HAS_PTHREAD_LIB": "OFF",
    }
    build = scratch / "build"
    subprocess.run(["cmake", "-S", tree / "runtimes", "-B", build, "-G", "Ninja",
                    *(f"-D{key}={value}" for key, value in config.items())], env=env, check=True)
    count = audit_compiles(build / "compile_commands.json", sysroot, filesystem=filesystem)
    subprocess.run(["cmake", "--build", build, "--target", "cxx_static",
                    "--parallel", str(jobs)], env=env, check=True)
    archive, headers = build / "lib" / LIBCXX, build / "include/c++/v1"
    sdk.require_archive(archive)
    config_site = (headers / "__config_site").read_text()
    if "#define _LIBCPP_HAS_MUSL_LIBC 1" not in config_site:
        raise ValueError("generated libc++ headers do not describe the musl profile")
    if f"#define _LIBCPP_HAS_FILESYSTEM {int(filesystem)}\n" not in config_site:
        raise ValueError("generated libc++ headers do not match the selected filesystem profile")
    return archive, headers, count


def build_smoke(package, scratch, sysroot, llvm_bin, resource, stack, env, *, filesystem=False):
    profile = sdk.emit_profile(sysroot, scratch / "profiles", "static")
    _, lld = sdk.llvm_tools(llvm_bin, env, exact_token=True)
    fixture = FILESYSTEM_FIXTURE if filesystem else FIXTURE
    name = "cpp20_libcxx_filesystem" if filesystem else "cpp20_libcxx_static"
    obj, binary = scratch / "smoke.o", package / "overlay/app" / name
    binary.parent.mkdir(parents=True)
    # Pinned libc++'s C wrappers must precede musl for include_next.
    sdk.profile_step(profile, llvm_bin, [fixture], obj, compile_only=True, trace=True,
                     compile_flags=["-D_GNU_SOURCE", "-I", str(package / "include/c++/v1"),
                                    "-isystem", str(resource / "include"), "-fasynchronous-unwind-tables"])
    start, libc = sdk.startup(False)
    library = package / "lib" / LIBCXX
    abi, unwind, builtins = stack
    link = sdk.link_command(lld, sysroot, False, True)
    linked = subprocess.check_output([*link, "--eh-frame-hdr", "-o", binary, start, "crti.o",
                                      obj, library, abi, unwind, builtins, libc, "crtn.o"],
                                     cwd=sysroot / "lib", env=env, text=True)
    sources = FILESYSTEM_OBJECTS if filesystem else ("string.cpp", "charconv.cpp")
    used = [(library, member) for member in sorted(sources)]
    used.extend(((abi, "stdlib_new_delete.cpp"), (unwind, "UnwindLevel1.c")))
    for link_archive, member in used:
        if not re.search(rf"{re.escape(str(link_archive))}\({re.escape(member)}\.(?:o|obj)\)", linked):
            raise ValueError(f"smoke did not select {member} from {link_archive.name}")
    if filesystem:
        for member in ("mkdir", "readdir", "rename", "remove"):
            if f"libc.a({member}.lo)" not in linked:
                raise ValueError(f"filesystem smoke did not select {member} from Dunit musl")
    sdk.require_profile_image(binary, False)
    subprocess.run([sys.executable, ROOT / "tools/check_userspace_elf.py", binary], env=env, check=True)
    return binary


def build(source, sysroot, llvm_bin, output, builtins_package, unwind_package, abi_package, jobs,
          *, filesystem=False):
    if output.is_symlink() or output.exists():
        raise ValueError(f"output directory already exists: {output}")
    sysroot = sysroot.resolve(strict=True)
    llvm_bin = llvm_bin.resolve(strict=True)
    output = output.resolve()
    sdk_root = sysroot.parent
    if (output.is_relative_to(sysroot)
            or (sdk_root / "sdk-manifest.json").is_file() and output.is_relative_to(sdk_root)
            or any(output.is_relative_to(directory.resolve(strict=True))
                   for directory in (builtins_package, unwind_package, abi_package))):
        raise ValueError("libc++ output must be outside the sysroot, sealed SDK and runtime packages")
    inputs = sdk.sysroot_inputs(sysroot, pie=False)
    builtins, builtins_sha = load_package(builtins_package, BUILTINS)
    unwind, unwind_sha = load_package(unwind_package, LIBUNWIND, sysroot_inputs=inputs)
    abi, abi_sha = load_package(abi_package, LIBCXXABI, sysroot_inputs=inputs,
                               unwind_sha256=unwind_sha, builtins_sha256=builtins_sha)
    env = sdk.safe_environment()
    for name in ("CC", "CXX", "ASM", "CFLAGS", "CPPFLAGS", "CXXFLAGS", "ASMFLAGS",
                 "LDFLAGS", "CMAKE_TOOLCHAIN_FILE", "CMAKE_GENERATOR", "CMAKE_PREFIX_PATH"):
        env.pop(name, None)
    tools = llvm_programs(llvm_bin, env)
    resource = Path(subprocess.check_output([tools["clang"], "--no-default-config", "-print-resource-dir"],
                                            env=env, text=True).strip()).resolve(strict=True)
    if not (resource / "include/stddef.h").is_file():
        raise ValueError(f"missing compiler resource headers under {resource}")
    with tempfile.TemporaryDirectory(prefix=".dunit-libcxx-", dir=output.parent) as temp:
        scratch = Path(temp)
        tree = extract_source(source, scratch)
        archive, headers, count = build_archive(tree, scratch, sysroot, resource, tools, env, jobs,
                                                filesystem=filesystem)
        package = scratch / "package"
        (package / "lib").mkdir(parents=True)
        shutil.copyfile(archive, package / "lib" / LIBCXX)
        shutil.copytree(headers, package / "include/c++/v1")
        shutil.copyfile(tree / "libcxx/LICENSE.TXT", package / "LICENSE.TXT")
        binary = build_smoke(package, scratch, sysroot, llvm_bin, resource, (abi, unwind, builtins), env,
                             filesystem=filesystem)
        metadata = {
            "target": sdk.TARGET, "llvm_version": SOURCE_VERSION, "source_sha256": SOURCE_SHA256,
            "sysroot_inputs": inputs, "builtins_sha256": builtins_sha, "unwind_sha256": unwind_sha,
            "cxxabi_sha256": abi_sha, "archive_sha256": sdk.digest(archive), "smoke_sha256": sdk.digest(binary),
            "compile_commands": count, "profile": "static libc++ for Dunit musl core STL bootstrap",
        }
        if filesystem:
            metadata.update(profile="static libc++ for Dunit musl filesystem bootstrap", filesystem=True)
        (package / "build.json").write_text(json.dumps(metadata, indent=2, sort_keys=True) + "\n")
        package.rename(output)
    print(f"[LIBCXX] {output / 'lib' / LIBCXX} sha256={metadata['archive_sha256']}")
    print(f"[LIBCXX] {output / 'overlay'} smoke sha256={metadata['smoke_sha256']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-archive", required=True, type=Path,
                        help=f"official {SOURCE_ROOT}.tar.xz release asset")
    parser.add_argument("--sysroot", required=True, type=Path, help="prepared Dunit musl sysroot")
    parser.add_argument("--llvm-bin", required=True, type=Path, help="official pinned LLVM bin directory")
    parser.add_argument("--builtins-package", required=True, type=Path)
    parser.add_argument("--unwind-package", required=True, type=Path)
    parser.add_argument("--cxxabi-package", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path, help="new directory for static package and overlay")
    parser.add_argument("--filesystem", action="store_true",
                        help="build the opt-in filesystem variant and its native smoke instead of the default profile")
    parser.add_argument("--jobs", type=int, default=4)
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    try:
        build(args.source_archive, args.sysroot, args.llvm_bin, args.output, args.builtins_package,
              args.unwind_package, args.cxxabi_package, args.jobs, filesystem=args.filesystem)
    except (OSError, ValueError, tarfile.TarError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
