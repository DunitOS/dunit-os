#!/usr/bin/env python3
"""Build a native x86_64-dunit C++20 executable against a prepared musl sysroot.

The bootstrap uses pinned Clang and LLD, the musl C headers and native startup
objects. It builds static ET_EXEC by default or a musl-linked PIE with --pie.
The sources must use the C ABI libraries and the compiler's C++ language support.
Standard-library headers, exception handling, RTTI and C++ runtime libraries
are outside this bootstrap profile. A generated --profile selects one link
mode for independent -c and --link-only steps in an external project.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile


LLVM_VERSION = "23.1.5"
TARGET = "x86_64-unknown-dunit"
INTERPRETER = "/system/lib/ld-musl-x86_64.so.1"
LOADER_INPUT = f"lib/{Path(INTERPRETER).name}"
PROFILE_NAME = "dunit-cxx20-bootstrap"
PROFILE_VERSION = 1
SEARCH_ENV = (
    "CPATH", "C_INCLUDE_PATH", "CPLUS_INCLUDE_PATH", "OBJC_INCLUDE_PATH",
    "OBJCPLUS_INCLUDE_PATH", "LIBRARY_PATH", "COMPILER_PATH", "GCC_EXEC_PREFIX",
    "SDKROOT", "CCC_OVERRIDE_OPTIONS",
)


def llvm_tools(directory, environment, *, exact_token=False):
    if directory is None:
        compiler = shutil.which("clang++")
        if compiler is None:
            raise ValueError(f"add LLVM {LLVM_VERSION} to PATH or pass --llvm-bin")
        directory = Path(compiler).parent
    directory = directory.resolve(strict=True)
    clang, lld = (directory / name for name in ("clang++", "ld.lld"))
    # Preserve the source-to-ELF bootstrap's original banner recognition.
    boundary = r"(?=\s|$)" if exact_token else r"\b"
    for program, label in ((clang, "clang version"), (lld, "LLD")):
        banner = subprocess.check_output([program, "--version"], env=environment, text=True)
        version = re.search(rf"\b{label} ([0-9]+\.[0-9]+\.[0-9]+){boundary}", banner)
        if version is None or version.group(1) != LLVM_VERSION:
            raise ValueError(f"{program} must report {label} {LLVM_VERSION}")
    return clang, lld


def safe_environment():
    environment = os.environ.copy()
    for name in SEARCH_ENV:
        environment.pop(name, None)
    return environment


def startup(pie):
    return ("Scrt1.o", "libc.so") if pie else ("crt1.o", "libc.a")


def compile_command(clang, sysroot, pie, trace):
    compile_args = [
        clang, "--no-default-config", f"--target={TARGET}", f"--sysroot={sysroot}",
        "-nostdinc", "-isystem", sysroot / "include", "-x", "c++", "-std=c++20", "-O2",
        "-Wall", "-Wextra", "-fno-exceptions", "-fno-rtti", "-fno-stack-protector",
        "-fPIE" if pie else "-fno-pic",
    ]
    if trace:
        compile_args.append("-v")
    return compile_args


def link_command(lld, sysroot, pie, trace):
    link_args = [
        lld, "-m", "elf_x86_64", f"--sysroot={sysroot}", "--fatal-warnings", "--no-undefined",
        "-z", "separate-loadable-segments", "-z", "noexecstack", "-z", "relro", "-z", "now",
    ]
    if pie:
        link_args.extend(("-pie", "--dynamic-linker", INTERPRETER))
    else:
        link_args.append("-static")
    if trace:
        link_args.append("--trace")

    return link_args


def build(sysroot, llvm_bin, sources, output, *, pie=False, trace=False):
    sysroot = sysroot.resolve(strict=True)
    sources = [source.resolve(strict=True) for source in sources]
    output = output.absolute()
    if output.resolve() in sources:
        raise ValueError("output aliases an input source")

    start, libc = startup(pie)
    for name in ("include/stdio.h", f"lib/{start}", "lib/crti.o", f"lib/{libc}", "lib/crtn.o"):
        path = sysroot / name
        if not path.is_file() or not path.resolve().is_relative_to(sysroot):
            raise ValueError(f"missing Dunit sysroot input {path}")

    environment = safe_environment()
    clang, lld = llvm_tools(llvm_bin, environment)
    compile_args = compile_command(clang, sysroot, pie, trace)
    link_args = link_command(lld, sysroot, pie, trace)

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


def digest(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def check_elf_type(header, kind, path):
    if (len(header) != 64 or header[:7] != b"\x7fELF\x02\x01\x01"
            or struct.unpack_from("<HH", header, 16) != (kind, 62)):
        raise ValueError(f"expected x86-64 ELF type {kind}: {path}")


def require_elf(path, kind):
    with path.open("rb") as file:
        check_elf_type(file.read(64), kind, path)


def require_profile_image(path, pie):
    # Match the kernel's auxiliary PHDR table contract, not its full loader.
    # Only the opt-in link step uses this preflight, before publishing output.
    entry = struct.Struct("<IIQQQQQQ")
    with path.open("rb") as file:
        header = file.read(64)
        check_elf_type(header, 3 if pie else 2, path)
        version, = struct.unpack_from("<I", header, 20)
        offset, = struct.unpack_from("<Q", header, 32)
        ehsize, phsize, phnum = struct.unpack_from("<HHH", header, 52)
        file_size = os.fstat(file.fileno()).st_size
        table_size = phsize * phnum
        if (version != 1 or ehsize != len(header) or phsize != entry.size
                or not 1 <= phnum <= 256 or offset % 8 or offset > file_size
                or table_size > file_size - offset):
            raise ValueError(f"invalid ELF program-header table: {path}")
        file.seek(offset)
        table = file.read(table_size)
        if len(table) != table_size:
            raise ValueError(f"truncated ELF program-header table: {path}")

    mapped = declared = None
    for kind, _, start, vaddr, _, filesz, memsz, _ in entry.iter_unpack(table):
        if kind == 6:  # PT_PHDR
            if declared is not None or start != offset or filesz != table_size or memsz != filesz:
                raise ValueError(f"inconsistent PT_PHDR: expected offset {offset:#x} and exactly "
                                 f"{table_size} file and memory bytes: {path}")
            declared = vaddr
        if kind != 1 or start > offset:  # PT_LOAD containing the whole table
            continue
        delta = offset - start
        if filesz < delta + table_size:
            continue
        address = vaddr + delta
        if (filesz > memsz or filesz > file_size - start
                or table_size > (1 << 64) - 1 - address
                or (mapped is not None and mapped != address)):
            raise ValueError(f"invalid ELF program-header table mapping: {path}")
        mapped = address
    if (declared is not None and declared != mapped) or (pie and mapped is None):
        raise ValueError(f"ELF program-header table lacks a consistent file-backed LOAD mapping: {path}")


def require_archive(path):
    with path.open("rb") as file:
        if file.read(8) != b"!<arch>\n":
            raise ValueError(f"expected ordinary archive (not thin): {path}")


def sysroot_inputs(sysroot, pie):
    start, libc = startup(pie)
    include = sysroot / "include"
    if include.resolve(strict=True) != include:
        raise ValueError("Dunit sysroot include directory may not be redirected")
    for header in include.rglob("*"):
        if header.is_symlink() and not header.resolve(strict=True).is_relative_to(include):
            raise ValueError(f"header symlink escapes Dunit sysroot includes: {header}")
    inputs = {
        "include/stdio.h": None, "include/string.h": None, "include/dunit/syscall.h": None,
        f"lib/{start}": 1, "lib/crti.o": 1, "lib/crtn.o": 1,
        f"lib/{libc}": 3 if pie else 0,
    }
    if pie:
        inputs[LOADER_INPUT] = 3
    hashes = {}
    for name, kind in inputs.items():
        path = sysroot / name
        if not path.is_file() or not path.resolve().is_relative_to(sysroot):
            raise ValueError(f"missing or redirected Dunit sysroot input: {path}")
        if kind == 0:
            require_archive(path)
        elif kind is not None:
            require_elf(path, kind)
        hashes[name] = digest(path)
    if pie and hashes[LOADER_INPUT] != hashes["lib/libc.so"]:
        raise ValueError("Dunit musl loader and link-time libc.so differ")
    return hashes


def emit_profile(sysroot, output, mode):
    if mode not in ("static", "pie"):
        raise ValueError("unknown Dunit C++ bootstrap mode")
    sysroot = sysroot.resolve(strict=True)
    output = output.resolve()
    sdk_roots = (sysroot.parent, Path(__file__).resolve().parents[2])
    if output.is_relative_to(sysroot) or any(
            (sdk_root / "sdk-manifest.json").is_file() and output.is_relative_to(sdk_root)
            for sdk_root in sdk_roots):
        raise ValueError("C++ profiles need a writable directory outside the sysroot and sealed SDK")
    inputs = sysroot_inputs(sysroot, mode == "pie")
    data = {
        "schema_version": PROFILE_VERSION, "profile": PROFILE_NAME, "target": TARGET,
        "llvm_version": LLVM_VERSION, "mode": mode,
        "sysroot": os.path.relpath(sysroot, output), "inputs": inputs,
    }
    output.mkdir(parents=True, exist_ok=True)
    path = output / f"cxx-bootstrap-{mode}.json"
    with tempfile.TemporaryDirectory(prefix=".dunit-cxx-profile-", dir=output) as temp:
        staged = Path(temp) / path.name
        staged.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n")
        staged.replace(path)
    return path


def emit_project_toolchain(profile, driver, mode, backend):
    """Emit shared compiler launchers and a build-system-specific cross file."""
    directory = profile.parent
    templates = driver.parent / "templates"
    wrapper = directory / f"dunit-cxx-{mode}"
    c_wrapper = directory / f"dunit-cc-{mode}"
    launchers = [c_wrapper, wrapper]
    if backend == "cmake":
        toolchain = directory / f"toolchain-cxx-{mode}.cmake"
        body = (templates / "toolchain-cxx.cmake.in").read_text()
    elif backend == "meson":
        toolchain = directory / f"meson-cxx-{mode}.cross"
        launchers.append(directory / f"dunit-ar-{mode}")
        root = json.loads(profile.read_text())["sysroot"]
        if any(c in root for c in ("\n", "\r", "\x00", "'''", "@DIRNAME@", "@GLOBAL_SOURCE_ROOT@")):
            raise ValueError("relative sysroot path contains a Meson cross-file delimiter")
        body = (templates / "meson-cxx.cross.in").read_text()
    else:
        raise ValueError(f"unknown Dunit C++ bootstrap build system: {backend}")
    values = {"MODE": mode, "TARGET": TARGET}
    if backend == "meson":
        values["RELATIVE_SYSROOT"] = root
    body = re.sub(r"@(MODE|TARGET|RELATIVE_SYSROOT)@", lambda m: values[m[1]], body)
    with tempfile.TemporaryDirectory(prefix=".dunit-cxx-project-", dir=directory) as tmp:
        staged = Path(tmp)
        # repr quotes a relative path as a Python literal; no shell expansion.
        values = {"DRIVER": repr(os.path.relpath(driver, directory)), "PROFILE": repr(profile.name)}
        launcher = re.sub(r"@(DRIVER|PROFILE)@", lambda m: values[m[1]],
                          (templates / "cxx-project-driver.py.in").read_text())
        for path in launchers:
            (staged / path.name).write_text(launcher)
            (staged / path.name).chmod(0o755)
        (staged / toolchain.name).write_text(body)
        for path in launchers:
            (staged / path.name).replace(path)
        (staged / toolchain.name).replace(toolchain)
    return toolchain


def load_profile(path):
    path = path.resolve(strict=True)
    data = json.loads(path.read_text())
    fixed = {"schema_version": PROFILE_VERSION, "profile": PROFILE_NAME, "target": TARGET,
             "llvm_version": LLVM_VERSION}
    if (not isinstance(data, dict) or set(data) != {*fixed, "mode", "sysroot", "inputs"}
            or any(type(data[key]) is not type(value) or data[key] != value for key, value in fixed.items())
            or data["mode"] not in ("static", "pie") or not isinstance(data["sysroot"], str)
            or not data["sysroot"] or Path(data["sysroot"]).is_absolute()):
        raise ValueError("invalid Dunit C++ bootstrap profile")
    sysroot = (path.parent / data["sysroot"]).resolve(strict=True)
    pie = data["mode"] == "pie"
    if data["inputs"] != sysroot_inputs(sysroot, pie):
        raise ValueError("Dunit C++ bootstrap sysroot inputs changed; regenerate the profile")
    return sysroot, pie


def profile_step(profile, llvm_bin, inputs, output, *, compile_only, trace,
                 compile_flags=(), link_flags=(), archive_groups=()):
    sysroot, pie = load_profile(profile)
    inputs = [path.resolve(strict=True) for path in inputs]
    output = output.absolute()
    resolved_output = output.resolve()
    if resolved_output in (*inputs, profile.resolve()) or resolved_output.is_relative_to(sysroot):
        raise ValueError("profile output may not replace an input, profile or sysroot file")
    if compile_only and len(inputs) != 1:
        raise ValueError("-c requires exactly one C++ source")
    if not compile_only:
        for path in inputs:
            if path.suffix in (".o", ".obj"):
                require_elf(path, 1)
            elif path.suffix == ".a":
                require_archive(path)
            else:
                raise ValueError(f"--link-only accepts ELF .o/.obj and ordinary .a inputs: {path}")
    environment = safe_environment()
    clang, lld = llvm_tools(llvm_bin, environment, exact_token=True)
    with tempfile.TemporaryDirectory(prefix=".dunit-cxx-", dir=output.parent) as temp:
        staged = Path(temp) / "artifact"
        if compile_only:
            command = compile_command(clang, sysroot, pie, trace)
            subprocess.run([*command, *compile_flags, "-c", *inputs, "-o", staged], env=environment, check=True)
            require_elf(staged, 1)
        else:
            start, libc = startup(pie)
            command = link_command(lld, sysroot, pie, trace)
            for first, last in reversed(archive_groups):
                inputs.insert(last, "--end-group")
                inputs.insert(first, "--start-group")
            subprocess.run([*command, *link_flags, "-o", staged, start, "crti.o", *inputs, libc, "crtn.o"],
                           cwd=sysroot / "lib", env=environment, check=True)
            require_profile_image(staged, pie)
        staged.replace(output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    root = parser.add_mutually_exclusive_group(required=True)
    root.add_argument("--sysroot", type=Path, help="prepared Dunit musl sysroot (source-to-ELF bootstrap)")
    root.add_argument("--profile", type=Path, help="generated opt-in C++ bootstrap profile")
    step = parser.add_mutually_exclusive_group()
    step.add_argument("-c", action="store_true", help="with --profile, compile one source to an object")
    step.add_argument("--link-only", action="store_true", help="with --profile, link explicit objects and archives")
    parser.add_argument("--llvm-bin", type=Path,
                        help=f"directory containing clang++ and ld.lld {LLVM_VERSION} (defaults to clang++ in PATH)")
    parser.add_argument("--pie", action="store_true", help="link against native shared musl")
    parser.add_argument("--trace", action="store_true", help="print compiler header search and linker inputs")
    parser.add_argument("-o", required=True, type=Path, help="output ELF")
    parser.add_argument("sources", nargs="+", type=Path, help="C++ sources, or explicit .o/.a inputs for --link-only")
    args = parser.parse_args()
    try:
        if args.profile is not None:
            if args.pie or not (args.c or args.link_only):
                parser.error("--profile selects the link mode and requires -c or --link-only")
            profile_step(args.profile, args.llvm_bin, args.sources, args.o,
                         compile_only=args.c, trace=args.trace)
        else:
            if args.c or args.link_only:
                parser.error("-c and --link-only require --profile")
            build(args.sysroot, args.llvm_bin, args.sources, args.o, pie=args.pie, trace=args.trace)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    except subprocess.CalledProcessError as error:
        parser.exit(error.returncode, f"C++20 build failed ({error.returncode})\n")


if __name__ == "__main__":
    main()
