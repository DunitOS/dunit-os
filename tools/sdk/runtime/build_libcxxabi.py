#!/usr/bin/env python3
"""Build standalone static libc++abi and a native Dunit exception fixture."""

import argparse
import hashlib
import json
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile

from build_compiler_rt import (
    ARCHIVE as BUILTINS, SOURCE_ROOT, SOURCE_SHA256, SOURCE_VERSION,
    extract_source, llvm_programs, require_probe_paths, sdk,
)

from prepare_builtins_smoke import readelf_metadata


ROOT = Path(__file__).resolve().parents[3]
SOURCE_TREES = ("cmake", "llvm/cmake", "runtimes", "third-party", "libunwind", "libcxxabi", "libcxx")
UNWIND = "lib/libunwind.a"
ABI = "lib/libc++abi.a"
ABI_SYMBOLS = {"__cxa_throw", "__cxa_rethrow", "__cxa_begin_catch", "__gxx_personality_v0"}
TLS_ENTRY = "__cxa_thread_atexit"
TLS_PROVIDER = "__cxa_thread_atexit_impl"
TLS_SOURCE = "libcxxabi/src/cxa_thread_atexit.cpp"
TLS_GUARD = "#if defined(__linux__) || defined(__Fuchsia__)"


# Static builds use only exact verified Dunit libc.a lineages.
GUARD_IDENTITY = "native_guard_thread_identity"
GUARD_LIBC_ARCHIVE_SHA256 = "5d7b25547537849f735c0bea1eca5dd7876480eb5d9e253a0ac08ad9f4e417e9"
# Candidate musl commit 3e98ba4e: exact static-only qualification.
# Its matching shared libc and loader are not qualified here.
GUARD_STATIC_CANDIDATE_LIBC_SHA256 = "f183d7fbd4167e97367371052d25b981a6a42ed90935dd73ff5d8c8ce6297bbc"
# Separately qualified strict main-stack candidate; static only.
GUARD_STRICT_STACK_STATIC_LIBC_SHA256 = "4c018503f82c25b84898206260c2347ff4b5e54f61a284d550953e2e30b3a138"
GUARD_HEADER = "libcxxabi/src/cxa_guard_impl.h"
GUARD_OBJECT = "cxa_guard.cpp.o"
GUARD_SOURCE_SHA256 = "a797e74fdd91db19cfe8df5ce8a8a8b5ac1ecc0386fe9675476c786b40d34853"
GUARD_ADAPTED_SHA256 = "1e11232ed30870f1714576f1aef28fd4e825c15f83b6aa607fe472d7f648ff49"
GUARD_UPSTREAM = b"""#elif defined(SYS_gettid) && _LIBCPP_HAS_THREAD_API_PTHREAD
uint32_t PlatformThreadID() {
  static_assert(sizeof(pid_t) == sizeof(uint32_t), "");
  return static_cast<uint32_t>(syscall(SYS_gettid));
}
"""
GUARD_DUNIT = b"""#elif _LIBCPP_HAS_THREAD_API_PTHREAD
uint32_t PlatformThreadID() {
  static_assert(sizeof(pid_t) == sizeof(uint32_t), "");
  const pid_t tid = ::gettid();
  if (tid <= 0)
    ABORT_WITH_MESSAGE("Dunit libc++abi guard requires a positive native thread ID");
  return static_cast<uint32_t>(tid);
}
"""


def verified_archive(package, relative, sysroot_inputs=None):
    archive = package / relative
    metadata = package / "build.json"
    if not archive.resolve(strict=True).is_relative_to(package):
        raise ValueError(f"runtime archive escapes its package: {archive}")
    if not metadata.resolve(strict=True).is_relative_to(package):
        raise ValueError(f"runtime receipt escapes its package: {metadata}")
    sdk.require_archive(archive)
    expected = {"target": sdk.TARGET, "llvm_version": SOURCE_VERSION,
                "source_sha256": SOURCE_SHA256, "archive_sha256": sdk.digest(archive)}
    if sysroot_inputs is not None:
        expected["sysroot_inputs"] = sysroot_inputs
    actual = json.loads(metadata.read_text())
    if not isinstance(actual, dict) or any(actual.get(key) != value for key, value in expected.items()):
        raise ValueError(f"runtime provenance mismatch: {package}")
    return archive


def exported_symbols(llvm_nm, path, env):
    stdout = subprocess.check_output(
        [llvm_nm, "--defined-only", "--extern-only", "--format=posix", path], env=env, text=True,
    )
    return {parts[0] for line in stdout.splitlines() if (parts := line.split())}


def archive_symbol_kinds(llvm_nm, path, symbol, env, *, defined):
    selector = "--defined-only" if defined else "--undefined-only"
    stdout = subprocess.check_output(
        [llvm_nm, selector, "--extern-only", "--format=posix", path], env=env, text=True,
    )
    return [parts[1] for line in stdout.splitlines() if len(parts := line.split()) >= 2
            and parts[0] == symbol]


def strong_archive_function(llvm_nm, path, symbol, env):
    kinds = archive_symbol_kinds(llvm_nm, path, symbol, env, defined=True)
    if kinds and kinds != ["T"]:
        raise ValueError(f"{path}: expected one strong text definition of {symbol}, got {kinds}")
    return bool(kinds)


def verify_tls_archive(llvm_nm, artifact, native_tls, env):
    if strong_archive_function(llvm_nm, artifact, TLS_ENTRY, env) != native_tls:
        raise ValueError("libc++abi TLS wrapper does not match the native libc provider")
    if native_tls and archive_symbol_kinds(
            llvm_nm, artifact, TLS_PROVIDER, env, defined=False) != ["U"]:
        raise ValueError("libc++abi TLS wrapper does not require the strong libc provider")


def enable_native_tls_wrapper(tree):
    # This file was selected from the verified source tarball. Change only the
    # export guard; the actual forwarding body and visibility are upstream.
    source = tree / TLS_SOURCE
    text = source.read_text()
    if text.splitlines().count(TLS_GUARD) != 1:
        raise ValueError("unexpected pinned libc++abi TLS wrapper guard")
    source.write_text(text.replace(TLS_GUARD + "\n",
                                   TLS_GUARD + " || defined(HAVE___CXA_THREAD_ATEXIT_IMPL)\n"))



def native_guard_receipt(sysroot, llvm_nm, env, *, allow_static_candidate=True):
    """Recognize exact native archive; shared builds must retain the old paired lineage."""
    libc = sysroot / "lib/libc.a"
    if not libc.is_file() or not libc.resolve(strict=True).is_relative_to(sysroot):
        raise ValueError("libc++abi native guard libc.a is missing or escapes the sysroot")
    actual = sdk.digest(libc)
    allowed = (GUARD_LIBC_ARCHIVE_SHA256,)
    if allow_static_candidate:
        allowed += (GUARD_STATIC_CANDIDATE_LIBC_SHA256, GUARD_STRICT_STACK_STATIC_LIBC_SHA256)
    if actual not in allowed:
        return None  # Never adapt an unverified or mismatched lineage.
    if not strong_archive_function(llvm_nm, libc, "gettid", env):
        raise ValueError("libc++abi native guard needs a strong libc.a gettid definition")
    return {"strategy": "dunit-musl-tcb-gettid-v1", "provider": "gettid",
            "upstream_guard_sha256": GUARD_SOURCE_SHA256,
            "adapted_guard_sha256": GUARD_ADAPTED_SHA256, "libc_archive_sha256": actual}


def adapt_guard_header(data):
    if hashlib.sha256(data).hexdigest() != GUARD_SOURCE_SHA256 or data.count(GUARD_UPSTREAM) != 1:
        raise ValueError("unexpected pinned libc++abi guard header or thread-id branch")
    adapted = data.replace(GUARD_UPSTREAM, GUARD_DUNIT, 1)
    if hashlib.sha256(adapted).hexdigest() != GUARD_ADAPTED_SHA256:
        raise ValueError("unexpected adapted libc++abi guard header identity")
    return adapted


def enable_native_guard(tree):
    # The caller owns a fresh private extraction from the verified LLVM tarball.
    # Never edit the original tarball, installed SDK, or a symlinked header.
    path = tree / GUARD_HEADER
    if path.is_symlink() or not path.resolve(strict=True).is_relative_to(tree):
        raise ValueError("libc++abi guard header escapes private extracted tree")
    path.write_bytes(adapt_guard_header(path.read_bytes()))


def verify_guard_archive(tools, path, env):
    members = subprocess.check_output([tools["llvm-ar"], "t", path], env=env, text=True).splitlines()
    if members.count(GUARD_OBJECT) != 1:
        raise ValueError("libc++abi archive needs one pinned C++ guard object")
    member = subprocess.check_output([tools["llvm-ar"], "p", path, GUARD_OBJECT], env=env)
    names = subprocess.check_output([tools["llvm-nm"], "--extern-only", "--format=posix", "-"],
                                    input=member, env=env).decode("utf-8")
    rows = [line.split()[:2] for line in names.splitlines()]
    symbols = {"gettid": ["U"], "syscall": [], "__cxa_guard_acquire": ["T"],
               "__cxa_guard_release": ["T"], "__cxa_guard_abort": ["T"]}
    for name, kinds in symbols.items():
        if [row[1] for row in rows if len(row) == 2 and row[0] == name] != kinds:
            raise ValueError(f"libc++abi guard object has unexpected native symbol: {name}")


def audit_compile_commands(records, sysroot, *, native_guard=False):
    commands = [record for record in records if "cxxabi_static_objects.dir/" in record["command"]]
    if not commands:
        raise ValueError("the upstream build produced no libc++abi compile commands")
    required = {f"--target={sdk.TARGET}", f"--sysroot={sysroot}", "--no-default-config",
                "-fPIC", "-nostdinc"}
    guard_compiles = 0
    for record in commands:
        args = shlex.split(record["command"])
        if native_guard and Path(record["file"]).name == "cxa_guard.cpp":
            guard_compiles += 1
            if "-D_GNU_SOURCE" not in args:
                raise ValueError("libc++abi native guard cannot see the musl gettid declaration")
        include = any(flag == "-isystem" and value == str(sysroot / "include")
                      for flag, value in zip(args, args[1:]))
        if not required <= set(args) or not include:
            source = Path(record["file"]).name
            raise ValueError(f"libc++abi compile lacks isolated Dunit sysroot, target or PIC flags: {source}")
    if native_guard and guard_compiles != 1:
        raise ValueError("expected one adapted libc++abi guard compile")
    return len(commands)


def compile_archive(tree, output, sysroot, tools, env, jobs):
    # The runtimes try-compiles are static archives, so discovery of linker
    # symbols via CMake would be optimistic. Check the real libc exports and
    # avoid declaring separate dl/pthread libraries where Dunit libc owns them.
    libc = exported_symbols(tools["llvm-nm"], sysroot / "lib/libc.a", env)
    if not {"fopen", "dladdr", "pthread_once", "pthread_mutex_lock"} <= libc:
        raise ValueError("the Dunit sysroot does not provide libc, dl and pthread exports")
    native_tls = strong_archive_function(tools["llvm-nm"], sysroot / "lib/libc.a", TLS_PROVIDER, env)
    if native_tls:
        enable_native_tls_wrapper(tree)
    guard = native_guard_receipt(sysroot, tools["llvm-nm"], env)
    if guard is not None:
        enable_native_guard(tree)
    resource = Path(subprocess.check_output(
        [tools["clang"], "--no-default-config", "-print-resource-dir"],
        env=env, text=True,
    ).strip()).resolve(strict=True)
    require_probe_paths(resource)
    if not (resource / "include/stddef.h").is_file():
        raise ValueError(f"missing compiler resource headers under {resource}")
    flags = shlex.join(("--no-default-config", "-nostdinc", "-isystem", str(sysroot / "include"),
                        "-isystem", str(resource / "include"), "-march=x86-64", "-D_GNU_SOURCE",
                        "-fasynchronous-unwind-tables", f"-ffile-prefix-map={tree.parent}=.",
                        f"-ffile-prefix-map={sysroot}=/dunit/sysroot",
                        f"-ffile-prefix-map={resource}=/dunit/clang-resource"))
    config = {
        "CMAKE_BUILD_TYPE": "Release",
        "CMAKE_SYSTEM_NAME": "Linux",  # POSIX CMake platforms, not the compiler target.
        "CMAKE_SYSTEM_PROCESSOR": "x86_64",
        "CMAKE_TRY_COMPILE_TARGET_TYPE": "STATIC_LIBRARY",
        "CMAKE_POSITION_INDEPENDENT_CODE": "ON",
        "CMAKE_SYSROOT": sysroot,
        "CMAKE_C_COMPILER": tools["clang"],
        "CMAKE_CXX_COMPILER": tools["clang++"],
        "CMAKE_ASM_COMPILER": tools["clang"],
        "CMAKE_C_COMPILER_TARGET": sdk.TARGET,
        "CMAKE_CXX_COMPILER_TARGET": sdk.TARGET,
        "CMAKE_ASM_COMPILER_TARGET": sdk.TARGET,
        "CMAKE_C_FLAGS": flags,
        "CMAKE_CXX_FLAGS": flags,
        "CMAKE_ASM_FLAGS": flags,
        "CMAKE_AR": tools["llvm-ar"],
        "CMAKE_RANLIB": tools["llvm-ranlib"],
        "CMAKE_NM": tools["llvm-nm"],
        "CMAKE_EXPORT_COMPILE_COMMANDS": "ON",
        # Header generation and upstream target prerequisites; this recipe
        # only publishes libc++abi, not libc++ or the in-tree unwinder.
        "LLVM_ENABLE_RUNTIMES": "libunwind;libcxxabi;libcxx",
        "LLVM_INCLUDE_TESTS": "OFF",
        "LIBCXXABI_ENABLE_EXCEPTIONS": "ON",
        "LIBCXXABI_USE_LLVM_UNWINDER": "ON",
        "LIBCXXABI_ENABLE_STATIC_UNWINDER": "OFF",
        "LIBCXXABI_HAS_PTHREAD_LIB": "OFF",
        "LIBCXXABI_HAS_CXA_THREAD_ATEXIT_IMPL": "ON" if native_tls else "OFF",
        "LIBCXX_HAS_MUSL_LIBC": "ON",
        "LIBCXX_HAS_PTHREAD_API": "ON",
        "LIBCXXABI_HAS_PTHREAD_API": "ON",
    }
    for runtime in ("LIBUNWIND", "LIBCXXABI", "LIBCXX"):
        config.update({f"{runtime}_ENABLE_SHARED": "OFF", f"{runtime}_ENABLE_STATIC": "ON",
                       f"{runtime}_INCLUDE_TESTS": "OFF", f"{runtime}_USE_COMPILER_RT": "ON"})
    subprocess.run(["cmake", "-S", tree / "runtimes", "-B", output, "-G", "Ninja",
                    *(f"-D{name}={value}" for name, value in config.items())], env=env, check=True)
    commands = json.loads((output / "compile_commands.json").read_text())
    count = audit_compile_commands(commands, sysroot, native_guard=guard is not None)
    subprocess.run(["cmake", "--build", output, "--target", "cxxabi_static", "--parallel", str(jobs)],
                   env=env, check=True)
    artifact = output / ABI
    sdk.require_archive(artifact)
    if not ABI_SYMBOLS <= exported_symbols(tools["llvm-nm"], artifact, env):
        raise ValueError("libc++abi archive is missing the exception implementation")
    verify_tls_archive(tools["llvm-nm"], artifact, native_tls, env)
    if guard is not None:
        verify_guard_archive(tools, artifact, env)
    return artifact, count, native_tls, guard


def link_smoke(result, scratch, sysroot, llvm_bin, abi, unwind, builtins, env):
    clang, lld = sdk.llvm_tools(llvm_bin, env, exact_token=True)
    objects = []
    for name in ("cpp20_cxxabi", "cpp20_cxxabi_throw"):
        source = ROOT / f"userspace/ctests/{name}.cpp"
        obj = scratch / f"{name}.o"
        subprocess.run([*sdk.compile_command(clang, sysroot, pie=False, trace=False),
                        "-fexceptions", "-frtti", "-Werror", "-c", source, "-o", obj],
                       env=env, check=True)
        sdk.require_elf(obj, 1)
        objects.append(obj)
    fixture = result / "overlay/app/cpp20_cxxabi"
    fixture.parent.mkdir(parents=True)
    trace = subprocess.run(
        [*sdk.link_command(lld, sysroot, pie=False, trace=True), "--eh-frame-hdr", "-o", fixture,
         "crt1.o", "crti.o", *objects, abi, unwind, builtins, "libc.a", "crtn.o"],
        cwd=sysroot / "lib", env=env, check=True, stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT, text=True,
    ).stdout
    for member in (f"{abi}(cxa_exception.cpp.o)", f"{abi}(cxa_personality.cpp.o)",
                   f"{unwind}(UnwindLevel1.c.obj)", f"{unwind}(UnwindRegistersRestore.S.obj)"):
        if member not in trace:
            raise ValueError(f"native link selected no matching runtime member: {member}")
    subprocess.run([sys.executable, ROOT / "tools/check_userspace_elf.py", fixture], env=env, check=True)
    phdrs = readelf_metadata(fixture, env)
    if "GNU_EH_FRAME" not in phdrs or "INTERP" in phdrs:
        raise ValueError("static fixture lacks a GNU unwind-table header or has PT_INTERP")
    (result / "smoke-link.log").write_text(trace + phdrs)
    return fixture


def build(args):
    sysroot = args.sysroot.resolve(strict=True)
    llvm_bin = args.llvm_bin.resolve(strict=True)
    unwind = args.libunwind_package.resolve(strict=True)
    builtins = args.builtins_package.resolve(strict=True)
    if args.output.is_symlink() or args.output.exists():
        raise ValueError(f"output directory already exists: {args.output}")
    output = args.output.resolve()
    sdk_root = sysroot.parent
    if (any(output.is_relative_to(path) for path in (sysroot, unwind, builtins))
            or ((sdk_root / "sdk-manifest.json").is_file() and output.is_relative_to(sdk_root))):
        raise ValueError("output must be outside the sysroot, sealed SDK and runtime inputs")
    require_probe_paths(output.parent, sysroot, llvm_bin)
    inputs = sdk.sysroot_inputs(sysroot, pie=False)
    unwind = verified_archive(unwind, UNWIND, inputs)
    builtins = verified_archive(builtins, BUILTINS)
    env = sdk.safe_environment()
    for name in ("CC", "CXX", "ASM", "CFLAGS", "CPPFLAGS", "CXXFLAGS", "ASMFLAGS",
                 "LDFLAGS", "CMAKE_TOOLCHAIN_FILE", "CMAKE_GENERATOR", "CMAKE_PREFIX_PATH"):
        env.pop(name, None)
    tools = llvm_programs(llvm_bin, env)
    with tempfile.TemporaryDirectory(prefix=".dunit-libcxxabi-", dir=output.parent) as temp:
        scratch = Path(temp)
        tree = extract_source(args.source_archive, scratch, SOURCE_TREES)
        artifact, commands, native_tls, guard = compile_archive(tree, scratch / "build", sysroot, tools, env, args.jobs)
        result = scratch / "result"
        fixture = link_smoke(result, scratch, sysroot, llvm_bin, artifact, unwind, builtins, env)
        (result / "lib").mkdir()
        (result / "include").mkdir()
        shutil.copyfile(artifact, result / ABI)
        shutil.copyfile(tree / "libcxxabi/LICENSE.TXT", result / "LICENSE.TXT")
        for header in ("cxxabi.h", "__cxxabi_config.h"):
            shutil.copyfile(tree / "libcxxabi/include" / header, result / "include" / header)
        metadata = {
            "target": sdk.TARGET, "llvm_version": SOURCE_VERSION, "source_sha256": SOURCE_SHA256,
            "archive_sha256": sdk.digest(artifact), "compile_commands": commands,
            "sysroot_inputs": inputs, "unwind_sha256": sdk.digest(unwind),
            "builtins_sha256": sdk.digest(builtins), "smoke_sha256": sdk.digest(fixture),
        }
        if native_tls:
            metadata["native_tls_destructors"] = True
        if guard is not None:
            metadata[GUARD_IDENTITY] = guard
        (result / "build.json").write_text(json.dumps(metadata, indent=2, sort_keys=True) + "\n")
        result.rename(output)
    print(f"[CXXABI] {output / ABI} sha256={metadata['archive_sha256']}")
    print(f"[CXXABI] {output / 'overlay/app/cpp20_cxxabi'} sha256={metadata['smoke_sha256']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-archive", required=True, type=Path,
                        help=f"official {SOURCE_ROOT}.tar.xz release asset")
    parser.add_argument("--sysroot", required=True, type=Path)
    parser.add_argument("--llvm-bin", required=True, type=Path)
    parser.add_argument("--libunwind-package", required=True, type=Path)
    parser.add_argument("--builtins-package", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path,
                        help="new directory outside input packages; parent must exist")
    parser.add_argument("--jobs", type=int, default=4)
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
