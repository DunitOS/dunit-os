#!/usr/bin/env python3
"""Stage a native Dunit libc++ threading fixture from existing static runtime packages."""

import re
import subprocess

from static_libcxx_smoke import ROOT, prepare, runtime_parser
from static_libcxx_smoke import validated_headers as package_headers


FIXTURE = ROOT / "tests/fixtures/cpp20-libcxx-threads/synchronization.cpp"


def validated_headers(directory):
    expected = ("_LIBCPP_HAS_THREADS", "_LIBCPP_HAS_THREAD_API_PTHREAD", "_LIBCPP_HAS_MUSL_LIBC")
    return package_headers(directory, expected, "native threaded musl profile")


def require_initialized_tls(info):
    matches = re.findall(r"^\s*TLS\s+(?:0x[0-9A-Fa-f]+\s+){3}(0x[0-9A-Fa-f]+)\s+(0x[0-9A-Fa-f]+)",
                         info, re.MULTILINE)
    if len(matches) != 1 or not 0 < int(matches[0][0], 16) <= int(matches[0][1], 16):
        raise ValueError("expected one initialized native PT_TLS segment")


def main():
    parser = runtime_parser(__doc__)
    args = parser.parse_args()
    try:
        digest = prepare(args.sysroot, args.llvm_bin, args.builtins_package, args.unwind_package,
                         args.cxxabi_package, args.libcxx_package, args.output, source=FIXTURE,
                         app="cpp20_libcxx_threads", headers_for=validated_headers,
                         libcxx_members=("atomic.cpp", "thread.cpp", "condition_variable.cpp"),
                         libc_members=("pthread_create", "pthread_join", "pthread_cond_timedwait"),
                         check_elf=require_initialized_tls, compile_flags=("-pthread",))
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))
    print(f"[LIBCXX-THREADS] {args.output / 'overlay'} smoke sha256={digest}")


if __name__ == "__main__":
    main()
