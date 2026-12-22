#!/usr/bin/env python3
"""Build the optional installed System native-C fixtures with pinned Dunit musl."""

import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tempfile

from check_userspace_elf import check, InvalidElf
from ensure_musl_sysroot import install_headers, native_cc_environment

ROOT = Path(__file__).resolve().parents[1]
MUSL_PATH = Path("toolchains/dunit-musl")
MUSL_URL = "https://github.com/DunitOS/dunit-musl.git"
# Keep this release lock in sync with the reviewed toolchains/dunit-musl gitlink.
MUSL_COMMIT = "7492af8fcdc070c546769403091930f7b55add76"
INTERPRETER = "ld-musl-x86_64.so.1"
SYSTEM_LIB = "/system/lib"
DEP = "libdunit_test_dep.so"
PLUGIN = "libdunit_test_plugin.so"
PIE = "musl_ldso"
NOPIE = "musl_ldso_nopie"
ARTIFACTS = (PIE, NOPIE, DEP, PLUGIN, "libc.so", INTERPRETER)
OUTPUT_NAME = "installed-native-c"
SYSROOT_NAME = "installed-native-c-sysroot"
OWNED_MARKER = ".installed-native-c-generated"
OWNED_BYTES = b"dunit-installed-native-c-v1\n"
MAX_ARTIFACT_BYTES = 8 * 1024 * 1024
HOST_SEARCH_ENV = {
    "CPATH", "C_INCLUDE_PATH", "CPLUS_INCLUDE_PATH", "OBJC_INCLUDE_PATH",
    "LIBRARY_PATH", "COMPILER_PATH", "GCC_EXEC_PREFIX", "GCC_SPECS",
    "CFLAGS", "CPPFLAGS", "CXXFLAGS", "LDFLAGS",
    "GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR",
    "DUNIT_MUSL_BUILDDIR",
}


def build_environment(environ=None):
    if environ is None:
        environ = os.environ
    result = {key: value for key, value in environ.items() if key not in HOST_SEARCH_ENV}
    result["LC_ALL"] = "C"
    return result


def git(root, *args, env):
    return subprocess.check_output(
        ["git", "-C", str(root), *args], env=env, text=True, stderr=subprocess.PIPE,
    ).strip()


def verify_submodule(root, env):
    gitlink = f"160000 commit {MUSL_COMMIT}\t{MUSL_PATH.as_posix()}"
    if git(root, "ls-tree", "HEAD", "--", str(MUSL_PATH), env=env) != gitlink:
        raise RuntimeError(f"repository must pin {MUSL_PATH} at {MUSL_COMMIT}")
    url = git(root, "config", "--file", ".gitmodules", "--get",
              f"submodule.{MUSL_PATH.as_posix()}.url", env=env)
    if url != MUSL_URL:
        raise RuntimeError(f"unexpected Dunit musl fork URL: {url}")
    source = root / MUSL_PATH
    producer = source / "tools/dunit/build-libc.sh"
    # An empty submodule directory can look like the parent git checkout.
    if (source.is_symlink() or not producer.is_file() or producer.is_symlink()
            or not os.access(producer, os.X_OK)
            or Path(git(source, "rev-parse", "--show-toplevel", env=env)).resolve() != source):
        raise RuntimeError(f"prepare the local Dunit musl submodule at {MUSL_COMMIT}; no fetch was attempted")
    if git(source, "rev-parse", "HEAD", env=env) != MUSL_COMMIT:
        raise RuntimeError(f"local Dunit musl must match gitlink {MUSL_COMMIT}")
    if git(source, "status", "--porcelain", "--untracked-files=all", env=env):
        raise RuntimeError("Dunit musl checkout must be clean")
    return producer


def sysroot_file(sysroot, relative, executable=False):
    path = sysroot / relative
    try:
        target = path.resolve(strict=True)
    except FileNotFoundError as error:
        raise RuntimeError(f"incomplete Dunit musl sysroot: missing {relative}") from error
    if (not target.is_relative_to(sysroot) or not target.is_file() or target.stat().st_size == 0
            or (executable and not os.access(target, os.X_OK))):
        raise RuntimeError(f"incomplete or external Dunit musl sysroot artifact: {relative}")
    return path


def verify_sysroot(sysroot):
    compiler = sysroot_file(sysroot, "bin/dunit-cc", executable=True)
    for path in ("include/stdio.h", "include/dunit/syscall.h", "lib/libc.a",
                 "lib/libc.so", f"lib/{INTERPRETER}", "lib/crt1.o", "lib/Scrt1.o",
                 "lib/crti.o", "lib/crtn.o"):
        sysroot_file(sysroot, path)
    return compiler


def read_payload(path):
    if not path.is_file() or not 0 < path.stat().st_size <= MAX_ARTIFACT_BYTES:
        raise RuntimeError(f"missing, empty or oversized native-C artifact: {path.name}")
    with path.open("rb") as stream:
        data = stream.read(MAX_ARTIFACT_BYTES + 1)
    if not 0 < len(data) <= MAX_ARTIFACT_BYTES:
        raise RuntimeError(f"unbounded native-C artifact: {path.name}")
    return data


def verify_elf(path, kind, app, runpath, required_needed, env):
    data = read_payload(path)
    try:
        check(data, allow_dynamic=True)
    except InvalidElf as error:
        raise RuntimeError(f"invalid native-C ELF {path.name}: {error}") from error
    actual_kind, = struct.unpack_from("<H", data, 16)
    phoff, = struct.unpack_from("<Q", data, 32)
    phnum, = struct.unpack_from("<H", data, 56)
    interp = []
    dynamics = 0
    for index in range(phnum):
        ptype, _, offset, _, _, size, _, _ = struct.unpack_from("<IIQQQQQQ", data, phoff + 56 * index)
        if ptype == 3:
            interp.append(data[offset:offset + size])
        dynamics += ptype == 2
    expected_interp = [f"{SYSTEM_LIB}/{INTERPRETER}\0".encode()] if app else []
    if actual_kind != kind or dynamics != 1 or interp != expected_interp:
        raise RuntimeError(f"unexpected ELF type, dynamic segment or interpreter in {path.name}")

    entries = subprocess.check_output(["readelf", "-dW", str(path)], env=env, text=True)
    tags = re.findall(r"\((NEEDED|RUNPATH|RPATH)\)[^\n]*\[([^\]\n]*)\]", entries)
    needed = {value for tag, value in tags if tag == "NEEDED"}
    paths = [(tag, value) for tag, value in tags if tag in ("RUNPATH", "RPATH")]
    if not set(required_needed).issubset(needed) or needed - {"libc.so", INTERPRETER, DEP, PLUGIN}:
        raise RuntimeError(f"unexpected link dependencies in {path.name}: {sorted(needed)}")
    if paths != ([("RUNPATH", SYSTEM_LIB)] if runpath else []):
        raise RuntimeError(f"unexpected dynamic library search path in {path.name}: {paths}")
    return {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}


def build_commands(root, compiler, output):
    sources = root / "userspace/ctests"
    common = [str(compiler), "-O2", "-Wall", "-Wextra", "-Werror", "-Wl,-z,relro,-z,now",
              "-Wl,--enable-new-dtags,-rpath,/system/lib"]
    dependency = [f"-L{output}", "-ldunit_test_dep"]
    return [
        common + ["-shared", f"-Wl,-soname,{DEP}", str(sources / "dso_dep.c"), "-o", str(output / DEP)],
        common + ["-shared", f"-Wl,-soname,{PLUGIN}", str(sources / "dso_plugin.c"), *dependency,
                  "-o", str(output / PLUGIN)],
        common + ["-dynamic", "-Wl,--hash-style=gnu", str(sources / "musl_ldso.c"), *dependency,
                  "-o", str(output / PIE)],
        common + ["-dynamic", "-no-pie", str(sources / "musl_ldso_nopie.c"), *dependency,
                  "-o", str(output / NOPIE)],
    ]


def verify_artifacts(output, env):
    roles = {
        PIE: (3, True, True, {"libc.so", DEP}),
        NOPIE: (2, True, True, {"libc.so", DEP}),
        DEP: (3, False, True, set()),
        PLUGIN: (3, False, True, {DEP}),
        "libc.so": (3, False, False, set()),
        INTERPRETER: (3, False, False, set()),
    }
    verified = {name: verify_elf(output / name, *roles[name], env) for name in ARTIFACTS}
    # The pinned fork materializes ld.so as a second name for the same musl ELF.
    if verified["libc.so"] != verified[INTERPRETER]:
        raise RuntimeError("Dunit musl loader and libc.so bytes differ")
    return verified


def publish(staged, output, sysroot):
    """Publish the validated pair without replacing unrelated or symlink paths."""
    paths = ((staged / SYSROOT_NAME, sysroot), (staged / OUTPUT_NAME, output))
    saved = []
    published = []
    try:
        for source, target in paths:
            if target.is_symlink() or (target.exists() and not target.is_dir()):
                raise RuntimeError(f"expected generated directory, not {target}")
            if target.exists():
                marker = target / OWNED_MARKER
                if (marker.is_symlink() or not marker.is_file() or marker.stat().st_size != len(OWNED_BYTES)
                        or marker.read_bytes() != OWNED_BYTES):
                    raise RuntimeError(f"refusing to replace unrecognized build directory: {target}")
                old = staged / f"previous-{target.name}"
                target.rename(old)
                saved.append((old, target))
            source.rename(target)
            published.append((target, source))
    except (OSError, RuntimeError):
        for target, source in reversed(published):
            target.rename(source)
        for old, target in reversed(saved):
            old.rename(target)
        raise


def build(root=ROOT):
    root = root.resolve()
    env = build_environment()
    producer = verify_submodule(root, env)
    build_dir = root / "build"
    if build_dir.is_symlink():
        raise RuntimeError("refusing a symlinked build directory")
    build_dir.mkdir(exist_ok=True)
    lock_path = build_dir / ".installed-native-c.lock"
    with os.fdopen(os.open(lock_path, os.O_CREAT | os.O_WRONLY | os.O_NOFOLLOW, 0o600), "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        with tempfile.TemporaryDirectory(prefix=".installed-native-c-", dir=build_dir) as folder:
            staged = Path(folder)
            sysroot = staged / SYSROOT_NAME
            output = staged / OUTPUT_NAME
            output.mkdir()
            # The pinned fork's producer cleans this directory before building.
            # Force it into our scratch area; neither an ambient override nor
            # the default development build directory should be touched.
            target_env = native_cc_environment(env)
            musl_env = dict(target_env, DUNIT_MUSL_BUILDDIR=str(staged / "musl-build"))
            subprocess.run([str(producer), str(sysroot)], cwd=root, env=musl_env, check=True)
            install_headers(root, sysroot)
            compiler = verify_sysroot(sysroot)
            for command in build_commands(root, compiler, output):
                subprocess.run(command, cwd=root, env=target_env, check=True)
            for name in ("libc.so", INTERPRETER):
                (output / name).write_bytes(read_payload(sysroot_file(sysroot, f"lib/{name}")))
            records = verify_artifacts(output, env)
            metadata = {"target": "x86_64-dunit", "musl_commit": MUSL_COMMIT, "artifacts": records}
            (output / "artifacts.json").write_text(json.dumps(metadata, indent=2, sort_keys=True) + "\n")
            for path in (sysroot, output):
                (path / OWNED_MARKER).write_bytes(OWNED_BYTES)
            publish(staged, build_dir / OUTPUT_NAME, build_dir / SYSROOT_NAME)
    print(f"[INSTALLED-NATIVE-C] artifacts verified in {build_dir / OUTPUT_NAME}")


if __name__ == "__main__":
    try:
        build()
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        print(f"[INSTALLED-NATIVE-C] failed: {error}", file=sys.stderr)
        sys.exit(1)
