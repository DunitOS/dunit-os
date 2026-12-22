#!/usr/bin/env python3
"""Build a standalone PIC compiler-rt builtins archive for Dunit musl."""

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


SOURCE_VERSION = "23.1.5"
SOURCE_SHA256 = "fb50b1eac93ddeb3aa8dab4cfe324dff74f4a9c2bdee6160c9e36188f8d06a6e"
SOURCE_ROOT = f"llvm-project-{SOURCE_VERSION}.src"
SOURCE_TREES = ("compiler-rt", "cmake", "third-party/siphash")
ARCHIVE = "libclang_rt.builtins-x86_64.a"
SMOKE_SYMBOLS = {"__udivti3", "__umodti3"}


def extract_source(archive, directory, source_trees=SOURCE_TREES):
    with archive.open("rb") as stream:
        actual = hashlib.file_digest(stream, "sha256").hexdigest()
        if actual != SOURCE_SHA256:
            raise ValueError(f"LLVM source SHA-256 mismatch: got {actual}, need {SOURCE_SHA256}")
        stream.seek(0)
        prefixes = tuple(f"{SOURCE_ROOT}/{tree}/" for tree in source_trees)
        with tarfile.open(fileobj=stream, mode="r|xz") as sources:
            members = (member for member in sources if member.name.startswith(prefixes))
            sources.extractall(directory, members=members, filter="data")
    return directory / SOURCE_ROOT


def llvm_programs(directory, env):
    if sdk.LLVM_VERSION != SOURCE_VERSION:
        raise ValueError("the compiler-rt source pin no longer matches the SDK LLVM version")
    sdk.llvm_tools(directory, env, exact_token=True)
    tools = {name: directory / name for name in ("clang", "clang++", "llvm-ar", "llvm-nm", "llvm-ranlib")}
    for name in ("clang", "llvm-ar", "llvm-nm", "llvm-ranlib"):
        banner = subprocess.check_output([tools[name], "--version"], env=env, text=True)
        label = "clang version" if name == "clang" else "LLVM version"
        if not re.search(rf"\b{label} {re.escape(SOURCE_VERSION)}(?=\s|$)", banner):
            raise ValueError(f"{tools[name]} must report {label} {SOURCE_VERSION}")
    return tools



def require_probe_paths(*paths):
    # LLVM 23.1.5 BuiltinTests.cmake splits its compiler probes on spaces
    # after discarding quoting. The build could otherwise look successful
    # while silently dropping -fPIC and other probed compiler flags.
    for path in paths:
        if any(c.isspace() or c in "\"';" for c in str(path)):
            raise ValueError(f"LLVM builtins configure needs paths without spaces or quotes: {path}")


def check_compile_commands(records):
    mandatory = {"--no-default-config", "-fPIC", "-nostdinc", "-fno-builtin",
                 "-fvisibility=hidden"}
    if not records:
        raise ValueError("the upstream builtins build produced no compile commands")
    for record in records:
        command = shlex.split(record["command"])
        target = (f"--target={sdk.TARGET}" in command or any(
            flag == "-target" and value == sdk.TARGET for flag, value in zip(command, command[1:])
        ))
        if not target or not mandatory <= set(command):
            path = Path(record["file"]).name
            raise ValueError(f"upstream builtins compile is missing Dunit target or PIC flags: {path}")

def build(archive, sysroot, llvm_bin, output, jobs):
    # Reject output inside a shipped SDK before probing the toolchain.
    sysroot = sysroot.resolve(strict=True)
    if output.is_symlink() or output.exists():
        raise ValueError(f"output directory already exists: {output}")
    output = output.resolve()
    sdk_root = sysroot.parent
    if output.is_relative_to(sysroot) or (
            (sdk_root / "sdk-manifest.json").is_file() and output.is_relative_to(sdk_root)):
        raise ValueError("builtins output must be outside the sysroot and sealed SDK")
    llvm_bin = llvm_bin.resolve(strict=True)
    require_probe_paths(output.parent, sysroot, llvm_bin)
    sdk.sysroot_inputs(sysroot, pie=False)
    env = sdk.safe_environment()
    for name in ("CC", "CXX", "ASM", "CFLAGS", "CPPFLAGS", "CXXFLAGS", "ASMFLAGS",
                 "LDFLAGS", "CMAKE_TOOLCHAIN_FILE", "CMAKE_GENERATOR", "CMAKE_PREFIX_PATH"):
        env.pop(name, None)
    tools = llvm_programs(llvm_bin, env)
    resource = Path(subprocess.check_output(
        [tools["clang"], "--no-default-config", "-print-resource-dir"],
        env=env, text=True,
    ).strip()).resolve(strict=True)
    require_probe_paths(resource)
    if not (resource / "include/stddef.h").is_file():
        raise ValueError(f"missing compiler resource headers under {resource}")
    with tempfile.TemporaryDirectory(prefix=".dunit-compiler-rt-", dir=output.parent) as temp:
        scratch = Path(temp)
        tree = extract_source(archive, scratch)
        # Keep upstream __FILE__ diagnostics and debug metadata reproducible
        # without embedding this build's temporary or SDK paths.
        path_flags = (f"-ffile-prefix-map={scratch}=.",
                      f"-ffile-prefix-map={sysroot}=/dunit/sysroot",
                      f"-ffile-prefix-map={resource}=/dunit/clang-resource")
        flags = ("--no-default-config", "-march=x86-64", "-nostdinc", "-isystem", str(sysroot / "include"),
                 "-isystem", str(resource / "include"), *path_flags)
        build_dir = scratch / "build"
        staging = scratch / "staging"
        product = scratch / "package"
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
            "CMAKE_EXPORT_COMPILE_COMMANDS": "ON",
            # Configure standalone just like LLVM's runtimes superbuild, without
            # discovering another installed LLVM package through llvm-config.
            "LLVM_RUNTIMES_BUILD": "ON",
            "COMPILER_RT_DEFAULT_TARGET_ONLY": "ON",
            # Generic core helpers only; emutls/exec-stack hooks are not ported.
            "COMPILER_RT_BAREMETAL_BUILD": "ON",
            "COMPILER_RT_BUILTINS_ENABLE_PIC": "ON",
            "COMPILER_RT_INCLUDE_TESTS": "OFF",
            "COMPILER_RT_OUTPUT_DIR": staging,
        }
        subprocess.run(["cmake", "-S", tree / "compiler-rt/lib/builtins", "-B", build_dir,
                        "-G", "Ninja", *(f"-D{key}={value}" for key, value in config.items())],
                       env=env, check=True)
        commands = json.loads((build_dir / "compile_commands.json").read_text())
        check_compile_commands(commands)
        subprocess.run(["cmake", "--build", build_dir, "--target", "clang_rt.builtins-x86_64",
                        "--parallel", str(jobs)], env=env, check=True)
        artifact = staging / "lib/generic" / ARCHIVE
        sdk.require_archive(artifact)
        defined = subprocess.check_output(
            [tools["llvm-nm"], "--defined-only", "--extern-only", "--format=posix", artifact],
            env=env, text=True,
        ).splitlines()
        symbols = {parts[0] for line in defined if (parts := line.split())}
        if missing := SMOKE_SYMBOLS - symbols:
            raise ValueError(f"builtins archive is missing {', '.join(sorted(missing))}")

        product.mkdir()
        shutil.copyfile(artifact, product / ARCHIVE)
        shutil.copyfile(tree / "compiler-rt/LICENSE.TXT", product / "LICENSE.TXT")
        metadata = {
            "target": sdk.TARGET,
            "llvm_version": SOURCE_VERSION,
            "source_sha256": SOURCE_SHA256,
            "archive_sha256": sdk.digest(artifact),
            "compile_commands": len(commands),
            "profile": "compiler-rt generic core builtins (PIC)",
        }
        (product / "build.json").write_text(json.dumps(metadata, indent=2) + "\n")
        product.rename(output)
    print(f"[CRT-BUILTINS] {output / ARCHIVE} sha256={metadata['archive_sha256']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-archive", required=True, type=Path,
                        help=f"official {SOURCE_ROOT}.tar.xz release asset")
    parser.add_argument("--sysroot", required=True, type=Path, help="prepared Dunit musl sysroot")
    parser.add_argument("--llvm-bin", required=True, type=Path, help="official pinned LLVM bin directory")
    parser.add_argument("--output", required=True, type=Path,
                        help="new directory outside the sysroot or sealed SDK; parent must exist")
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
