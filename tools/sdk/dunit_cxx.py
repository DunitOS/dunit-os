#!/usr/bin/env python3
"""Build a native x86_64-dunit C++20 executable against a prepared musl sysroot.

The bootstrap uses pinned Clang and LLD, the musl C headers and native startup
objects. It builds static ET_EXEC by default or a musl-linked PIE with --pie.
The sources must use the C ABI libraries and the compiler's C++ language support.
Standard-library headers, exception handling, RTTI and C++ runtime libraries
are outside this bootstrap profile.
"""

import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile


LLVM_VERSION = "23.1.5"
TARGET = "x86_64-unknown-dunit"
INTERPRETER = "/system/lib/ld-musl-x86_64.so.1"
SEARCH_ENV = (
    "CPATH", "C_INCLUDE_PATH", "CPLUS_INCLUDE_PATH", "OBJC_INCLUDE_PATH",
    "OBJCPLUS_INCLUDE_PATH", "LIBRARY_PATH", "COMPILER_PATH", "GCC_EXEC_PREFIX",
    "SDKROOT", "CCC_OVERRIDE_OPTIONS",
)


def llvm_tools(directory, environment):
    if directory is None:
        compiler = shutil.which("clang++")
        if compiler is None:
            raise ValueError(f"add LLVM {LLVM_VERSION} to PATH or pass --llvm-bin")
        directory = Path(compiler).parent
    directory = directory.resolve(strict=True)
    clang, lld = (directory / name for name in ("clang++", "ld.lld"))
    for program, label in ((clang, "clang version"), (lld, "LLD")):
        banner = subprocess.check_output([program, "--version"], env=environment, text=True)
        version = re.search(rf"\b{label} ([0-9]+\.[0-9]+\.[0-9]+)\b", banner)
        if version is None or version.group(1) != LLVM_VERSION:
            raise ValueError(f"{program} must report {label} {LLVM_VERSION}")
    return clang, lld


def build(sysroot, llvm_bin, sources, output, *, pie=False, trace=False):
    sysroot = sysroot.resolve(strict=True)
    sources = [source.resolve(strict=True) for source in sources]
    output = output.absolute()
    if output.resolve() in sources:
        raise ValueError("output aliases an input source")

    start, libc = ("Scrt1.o", "libc.so") if pie else ("crt1.o", "libc.a")
    for name in ("include/stdio.h", f"lib/{start}", "lib/crti.o", f"lib/{libc}", "lib/crtn.o"):
        path = sysroot / name
        if not path.is_file() or not path.resolve().is_relative_to(sysroot):
            raise ValueError(f"missing Dunit sysroot input {path}")

    environment = os.environ.copy()
    for name in SEARCH_ENV:
        environment.pop(name, None)
    clang, lld = llvm_tools(llvm_bin, environment)
    compile_args = [
        clang, "--no-default-config", f"--target={TARGET}", f"--sysroot={sysroot}",
        "-nostdinc", "-isystem", sysroot / "include", "-x", "c++", "-std=c++20", "-O2",
        "-Wall", "-Wextra", "-fno-exceptions", "-fno-rtti", "-fno-stack-protector",
        "-fPIE" if pie else "-fno-pic",
    ]
    link_args = [
        lld, "-m", "elf_x86_64", f"--sysroot={sysroot}", "--fatal-warnings", "--no-undefined",
        "-z", "separate-loadable-segments", "-z", "noexecstack", "-z", "relro", "-z", "now",
    ]
    if pie:
        link_args.extend(("-pie", "--dynamic-linker", INTERPRETER))
    else:
        link_args.append("-static")
    if trace:
        compile_args.append("-v")
        link_args.append("--trace")

    with tempfile.TemporaryDirectory(prefix=".dunit-cxx-", dir=output.parent) as temporary:
        directory = Path(temporary)
        objects = []
        for index, source in enumerate(sources):
            object_path = directory / f"{index}.o"
            subprocess.run([*compile_args, "-c", source, "-o", object_path], env=environment, check=True)
            objects.append(object_path)
        image = directory / "image"
        # Passing a relative libc.so records its guest name in DT_NEEDED. The
        # working directory resolves every runtime input directly in the sysroot.
        subprocess.run([*link_args, "-o", image, start, "crti.o", *objects, libc, "crtn.o"],
                       cwd=sysroot / "lib", env=environment, check=True)
        image.replace(output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sysroot", required=True, type=Path, help="prepared Dunit musl sysroot")
    parser.add_argument("--llvm-bin", type=Path,
                        help=f"directory containing clang++ and ld.lld {LLVM_VERSION} (defaults to clang++ in PATH)")
    parser.add_argument("--pie", action="store_true", help="link against native shared musl")
    parser.add_argument("--trace", action="store_true", help="print compiler header search and linker inputs")
    parser.add_argument("-o", required=True, type=Path, help="output ELF")
    parser.add_argument("sources", nargs="+", type=Path, help="C++ source files")
    args = parser.parse_args()
    try:
        build(args.sysroot, args.llvm_bin, args.sources, args.o, pie=args.pie, trace=args.trace)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    except subprocess.CalledProcessError as error:
        parser.exit(error.returncode, f"C++20 build failed ({error.returncode})\n")


if __name__ == "__main__":
    main()
