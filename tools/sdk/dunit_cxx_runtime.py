#!/usr/bin/env python3
"""Generate and use the opt-in static Dunit C++20 runtime SDK profile."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

# Importing the adjacent SDK module must not write __pycache__ into a sealed SDK.
sys.dont_write_bytecode = True
import dunit_cxx as bootstrap


PROFILE = "dunit-cxx20-runtime-static"
SCHEMA = 1
# Exact LLVM source release used by the runtime package producers.
SOURCE_PINS = {"23.1.5": "fb50b1eac93ddeb3aa8dab4cfe324dff74f4a9c2bdee6160c9e36188f8d06a6e"}
ARCHIVES = {
    "libcxx": "lib/libc++.a",
    "libcxxabi": "lib/libc++abi.a",
    "libunwind": "lib/libunwind.a",
    "builtins": "libclang_rt.builtins-x86_64.a",
}


def source_sha256():
    try:
        return SOURCE_PINS[bootstrap.LLVM_VERSION]
    except KeyError:
        raise ValueError("the SDK LLVM version has no qualified static runtime source pin") from None


def package_file(root, relative):
    path = (root / relative).resolve(strict=True)
    if not path.is_relative_to(root) or not path.is_file():
        raise ValueError(f"missing or redirected runtime package input: {root / relative}")
    return path


def header_hash(root, mandatory):
    if not root.is_dir() or root.resolve(strict=True) != root:
        raise ValueError(f"missing or redirected header directory: {root}")
    entries = {}
    for path in sorted(root.rglob("*")):
        if path.is_symlink() or (not path.is_dir() and not path.is_file()):
            raise ValueError(f"unsupported header tree entry: {path}")
        if path.is_file():
            entries[path.relative_to(root).as_posix()] = bootstrap.digest(path)
    if not entries or not set(mandatory) <= entries.keys():
        raise ValueError(f"incomplete header tree: {root}")
    return hashlib.sha256(json.dumps(entries, sort_keys=True).encode()).hexdigest()


def validate_inputs(sysroot, packages, resource_headers):
    sysroot_inputs = bootstrap.sysroot_inputs(sysroot, pie=False)
    archives = {}
    hashes = {}
    receipts = {}
    for name in ARCHIVES:
        root = packages[name]
        library = package_file(root, ARCHIVES[name])
        receipt = package_file(root, "build.json")
        bootstrap.require_archive(library)
        archives[name] = library
        hashes[name] = {"archive_sha256": bootstrap.digest(library),
                        "receipt_sha256": bootstrap.digest(receipt)}
        receipts[name] = json.loads(receipt.read_text())

    dependencies = {
        "builtins": {},
        "libunwind": {"sysroot_inputs": sysroot_inputs},
        "libcxxabi": {"sysroot_inputs": sysroot_inputs, "unwind_sha256": hashes["libunwind"]["archive_sha256"],
                     "builtins_sha256": hashes["builtins"]["archive_sha256"]},
        "libcxx": {"sysroot_inputs": sysroot_inputs, "unwind_sha256": hashes["libunwind"]["archive_sha256"],
                   "builtins_sha256": hashes["builtins"]["archive_sha256"],
                   "cxxabi_sha256": hashes["libcxxabi"]["archive_sha256"]},
    }
    # Validate in dependency order so an invalid lower-layer artifact is
    # diagnosed before its dependents' receipt mismatches.
    for name in reversed(ARCHIVES):
        receipt = receipts[name]
        expected = {"target": bootstrap.TARGET, "llvm_version": bootstrap.LLVM_VERSION,
                    "source_sha256": source_sha256(), "archive_sha256": hashes[name]["archive_sha256"],
                    **dependencies[name]}
        if not isinstance(receipt, dict) or any(receipt.get(key) != value for key, value in expected.items()):
            raise ValueError(f"runtime receipt does not match the pinned static package chain: {name}")

    headers = packages["libcxx"] / "include/c++/v1"
    definitions = set(package_file(packages["libcxx"], "include/c++/v1/__config_site").read_text().splitlines())
    if not {"#define _LIBCPP_ABI_VERSION 1", "#define _LIBCPP_HAS_MUSL_LIBC 1"} <= definitions:
        raise ValueError("libc++ headers do not describe the native Dunit musl ABI v1")
    fingerprints = {
        "sysroot_inputs": sysroot_inputs,
        "package_inputs": hashes,
        "musl_headers_sha256": header_hash(sysroot / "include", ("stdio.h", "dunit/syscall.h")),
        "libcxx_headers_sha256": header_hash(headers, ("__config_site", "vector", "string", "charconv")),
        "llvm_headers_sha256": header_hash(resource_headers, ("stddef.h",)),
    }
    return archives, headers, fingerprints


def toolchain(directory, env):
    clang, lld = bootstrap.llvm_tools(directory, env, exact_token=True)
    root = Path(subprocess.check_output([clang, "--no-default-config", "-print-resource-dir"],
                                       env=env, text=True).strip()).resolve(strict=True)
    return clang, lld, root / "include"


def profile_identity():
    return {"schema_version": SCHEMA, "profile": PROFILE, "target": bootstrap.TARGET,
            "llvm_version": bootstrap.LLVM_VERSION, "source_sha256": source_sha256()}


def writable_output(output, sysroot, packages, sources=()):
    if output.is_symlink():
        raise ValueError("output must not be a symbolic link")
    output = output.resolve()
    sdk_roots = (sysroot.parent, Path(__file__).resolve().parents[2])
    if (output in sources or any(output.is_relative_to(p) for p in (sysroot, *packages.values()))
            or any((root / "sdk-manifest.json").is_file() and output.is_relative_to(root)
                   for root in sdk_roots)):
        raise ValueError("output must not replace an input or write into the sysroot, runtime packages or sealed SDK")
    return output


def emit_profile(output, sysroot, packages, resource_headers):
    sysroot = sysroot.resolve(strict=True)
    packages = {key: value.resolve(strict=True) for key, value in packages.items()}
    output = writable_output(output, sysroot, packages)
    if output.exists():
        raise ValueError(f"runtime profile already exists: {output}")
    _, _, fingerprints = validate_inputs(sysroot, packages, resource_headers)
    data = {**profile_identity(), "sysroot": os.path.relpath(sysroot, output.parent),
            "packages": {name: os.path.relpath(root, output.parent) for name, root in packages.items()},
            "inputs": fingerprints}
    with tempfile.TemporaryDirectory(prefix=".dunit-static-runtime-profile-", dir=output.parent) as temp:
        staged = Path(temp) / "profile.json"
        staged.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n")
        os.link(staged, output)
    return output


def relative_directory(base, value):
    if (not isinstance(value, str) or not value or Path(value).is_absolute()
            or any(ord(char) < 32 for char in value)):
        raise ValueError("runtime profile requires relative directory paths")
    return (base / value).resolve(strict=True)


def load_profile(path, resource_headers):
    path = path.resolve(strict=True)
    data = json.loads(path.read_text())
    identity = profile_identity()
    if (not isinstance(data, dict) or set(data) != {*identity, "sysroot", "packages", "inputs"}
            or any(type(data[key]) is not type(value) or data[key] != value for key, value in identity.items())
            or not isinstance(data["packages"], dict) or data["packages"].keys() != ARCHIVES.keys()):
        raise ValueError("invalid static Dunit C++ runtime profile")
    sysroot = relative_directory(path.parent, data["sysroot"])
    packages = {name: relative_directory(path.parent, location) for name, location in data["packages"].items()}
    archives, headers, actual = validate_inputs(sysroot, packages, resource_headers)
    if actual != data["inputs"]:
        raise ValueError("runtime profile inputs changed; regenerate the profile")
    return sysroot, packages, archives, headers


def native_step(profile, llvm_bin, files, output, *, compile_only, trace):
    env = bootstrap.safe_environment()
    clang, lld, resource_headers = toolchain(llvm_bin, env)
    sysroot, packages, archives, headers = load_profile(profile, resource_headers)
    inputs = [p.resolve(strict=True) for p in files]
    output = writable_output(output, sysroot, packages, (*inputs, profile.resolve(), resource_headers))
    if any(output.is_relative_to(path) for path in (resource_headers, llvm_bin.resolve(strict=True),
                                                       clang.resolve().parent, lld.resolve().parent)):
        raise ValueError("output must be outside the LLVM resource headers and tool directories")
    with tempfile.TemporaryDirectory(prefix=".dunit-static-runtime-", dir=output.parent) as temp:
        artifact = Path(temp) / "artifact"
        if compile_only:
            command = [arg for arg in bootstrap.compile_command(clang, sysroot, pie=False, trace=trace)
                       if arg not in ("-fno-exceptions", "-fno-rtti")]
            subprocess.run([*command, "-I", headers, "-isystem", resource_headers,
                            "-fexceptions", "-frtti", "-fasynchronous-unwind-tables",
                            "-c", inputs[0], "-o", artifact], env=env, check=True)
            bootstrap.require_elf(artifact, 1)
        else:
            for path in inputs:
                bootstrap.require_elf(path, 1)
            command = bootstrap.link_command(lld, sysroot, pie=False, trace=trace)
            # Archive order is part of this profile. Users supply only native
            # application objects and cannot add search paths or host libraries.
            subprocess.run([*command, "--eh-frame-hdr", "-o", artifact, "crt1.o", "crti.o",
                            *inputs, "--start-group", *(archives[name] for name in ARCHIVES),
                            "libc.a", "--end-group", "crtn.o"],
                           env=env, cwd=sysroot / "lib", check=True)
            bootstrap.require_profile_image(artifact, pie=False)
        artifact.replace(output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    generate = commands.add_parser("generate", help="pin explicit native static runtime packages")
    generate.add_argument("--sysroot", type=Path, required=True)
    for name in ARCHIVES:
        generate.add_argument(f"--{name}-package", type=Path, required=True)
    generate.add_argument("--llvm-bin", type=Path, required=True)
    generate.add_argument("--output", type=Path, required=True, help="new profile JSON path")
    for choice, count in (("compile", 1), ("link", "+")):
        step = commands.add_parser(choice)
        step.add_argument("--profile", type=Path, required=True)
        step.add_argument("--llvm-bin", type=Path, required=True)
        step.add_argument("--trace", action="store_true")
        step.add_argument("-o", type=Path, required=True, dest="output")
        step.add_argument("files", metavar="SOURCE" if choice == "compile" else "OBJECT",
                          type=Path, nargs=count)
    args = parser.parse_args()
    try:
        if args.command == "generate":
            packages = {name: getattr(args, f"{name}_package") for name in ARCHIVES}
            _, _, resource_headers = toolchain(args.llvm_bin, bootstrap.safe_environment())
            print(f"[SDK] generated {emit_profile(args.output, args.sysroot, packages, resource_headers)}")
        else:
            native_step(args.profile, args.llvm_bin, args.files, args.output,
                        compile_only=args.command == "compile", trace=args.trace)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
