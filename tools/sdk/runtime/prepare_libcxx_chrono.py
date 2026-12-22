#!/usr/bin/env python3
"""Stage a native static libc++ chrono fixture with the Dunit SDK."""

import subprocess

from static_libcxx_smoke import ROOT, prepare, runtime_parser, validated_headers


FIXTURE = ROOT / "tests/fixtures/cpp20-libcxx-chrono/chrono.cpp"


def chrono_headers(directory):
    return validated_headers(directory, ("_LIBCPP_HAS_MUSL_LIBC", "_LIBCPP_HAS_MONOTONIC_CLOCK"),
                             "native musl clock profile")


def main():
    parser = runtime_parser(__doc__)
    args = parser.parse_args()
    try:
        digest = prepare(args.sysroot, args.llvm_bin, args.builtins_package, args.unwind_package,
                         args.cxxabi_package, args.libcxx_package, args.output, source=FIXTURE,
                         app="cpp20_libcxx_chrono", headers_for=chrono_headers, libcxx_members=("chrono.cpp",),
                         libc_members=("clock_gettime", "clock_nanosleep"), compile_flags=("-Werror",))
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))
    print(f"[LIBCXX-CHRONO] {args.output / 'overlay'} smoke sha256={digest}")


if __name__ == "__main__":
    main()
