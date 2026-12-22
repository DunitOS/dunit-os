"""Validate the opt-in shared Dunit C++20 packages and native dynamic ELFs."""

import json
import re
import subprocess

from dunit_cxx_runtime import ARCHIVES, bootstrap, header_hash, package_file, source_sha256


LIBS = {"libcxx": ("libc++.so.1", "libcxx_sha256"),
        "libcxxabi": ("libc++abi.so.1", "abi_sha256"),
        "libunwind": ("libunwind.so.1", "unwind_sha256")}
LIBC = "libc.so"
LIBCXX = LIBS["libcxx"][0]
LIBCXXABI = LIBS["libcxxabi"][0]
LIBUNWIND = LIBS["libunwind"][0]
NEEDED = {LIBCXX: [LIBCXXABI, LIBUNWIND, LIBC], LIBCXXABI: [LIBUNWIND, LIBC], LIBUNWIND: [LIBC]}
SONAME = re.compile(r"lib[A-Za-z0-9_+.-]+\.so(?:\.[0-9]+)*")


def image_metadata(path, *, pie, soname=(), dependencies=None):
    """Check target and dynamic identity before a new artifact can be used or published."""
    bootstrap.require_profile_image(path, pie=True)
    metadata = subprocess.check_output(
        ["readelf", "--wide", "-l", "-d", path],
        env={**bootstrap.safe_environment(), "LC_ALL": "C"}, text=True,
    )
    names = re.findall(r"\(SONAME\).*?\[([^]]+)\]", metadata)
    needed = re.findall(r"\(NEEDED\).*?\[([^]]+)\]", metadata)
    interpreters = re.findall(r"Requesting program interpreter: ([^]]+)", metadata)
    valid_name = names == [] if pie else (len(names) == 1 and SONAME.fullmatch(names[0]))
    if (not valid_name or len(needed) != len(set(needed)) or any(not SONAME.fullmatch(x) for x in needed)
            or (soname and names != list(soname)) or (dependencies is not None and needed != list(dependencies))
            or interpreters != ([bootstrap.INTERPRETER] if pie else [])
            or bool(re.search(r"^\s*INTERP\s", metadata, re.M)) != pie):
        raise ValueError(f"unexpected Dunit SONAME, dependencies or interpreter: {path}")
    if (not all(x in metadata for x in ("GNU_RELRO", "GNU_EH_FRAME", "BIND_NOW"))
            or re.search(r"\((?:RPATH|RUNPATH|TEXTREL)\)|\(FLAGS\).*?\bTEXTREL\b", metadata)):
        raise ValueError(f"Dunit dynamic ELF needs RELRO, NOW and EH_FRAME without search paths or TEXTREL: {path}")
    stack = [line.split()[6:-1] for line in metadata.splitlines() if line.strip().startswith("GNU_STACK ")]
    loads = [line.split()[6:-1] for line in metadata.splitlines() if line.strip().startswith("LOAD ")]
    if (not loads or len(stack) != 1 or "E" in "".join(stack[0])
            or any({"W", "E"} <= set("".join(f)) for f in loads)):
        raise ValueError(f"Dunit dynamic ELF needs W^X and a non-executable stack: {path}")
    return names, needed


def validate_shared(sysroot, packages, resource_headers):
    inputs = bootstrap.sysroot_inputs(sysroot, pie=True)
    files = {key: package_file(packages[key], f"lib/{soname}") for key, (soname, _) in LIBS.items()}
    files["builtins"] = package_file(packages["builtins"], ARCHIVES["builtins"])
    bootstrap.require_archive(files["builtins"])
    pinned = {key: {"library_sha256": bootstrap.digest(file)} for key, file in files.items()}
    expected = {"target": bootstrap.TARGET, "llvm_version": bootstrap.LLVM_VERSION,
                "source_sha256": source_sha256()}
    for key in ("builtins", "libunwind", "libcxxabi", "libcxx"):
        receipt = package_file(packages[key], "build.json")
        pinned[key]["receipt_sha256"] = bootstrap.digest(receipt)
        actual = json.loads(receipt.read_text())
        sha = pinned[key]["library_sha256"]
        if key == "builtins":
            facts = {"archive_sha256": sha}
        else:
            soname, field = LIBS[key]
            facts = {field: sha, "soname": soname, "sysroot_inputs": inputs}
            if key != "libunwind":
                facts.update(unwind_sha256=pinned["libunwind"]["library_sha256"],
                             builtins_sha256=pinned["builtins"]["library_sha256"])
            if key == "libcxx":
                facts["cxxabi_sha256"] = pinned["libcxxabi"]["library_sha256"]
            image_metadata(files[key], pie=False, soname=(soname,), dependencies=NEEDED[soname])
        if not isinstance(actual, dict) or any(actual.get(k) != v for k, v in (expected | facts).items()):
            raise ValueError(f"runtime receipt does not match the pinned shared package chain: {key}")
    headers = packages["libcxx"] / "include/c++/v1"
    definitions = set(package_file(packages["libcxx"], "include/c++/v1/__config_site").read_text().splitlines())
    if not {"#define _LIBCPP_ABI_VERSION 1", "#define _LIBCPP_HAS_MUSL_LIBC 1"} <= definitions:
        raise ValueError("libc++ headers do not describe the native Dunit musl ABI v1")
    return files, headers, {
        "sysroot_inputs": inputs,
        "package_inputs": pinned,
        "musl_headers_sha256": header_hash(sysroot / "include", ("stdio.h", "dunit/syscall.h")),
        "libcxx_headers_sha256": header_hash(headers, ("__config_site", "vector", "string", "charconv")),
        "llvm_headers_sha256": header_hash(resource_headers, ("stddef.h",)),
    }
