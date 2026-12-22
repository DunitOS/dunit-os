#!/usr/bin/env python3
"""Linux host control: exercise the real fixture through a write boundary witness."""

import argparse
import os
from pathlib import Path
import subprocess
import tempfile


FIXTURE = Path(__file__).resolve().parents[1] / "tests/fixtures/cpp20-runtime-workload"
PREFIX = "[CPP20-RUNTIME-WORKLOAD]"
BRIDGE = " threads CV atomic and chrono passed\n"
FILES = " filesystem records and cleanup passed\n"
WRAPPER = r"""
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

ssize_t __real_write(int fd, const void *buf, size_t count);
ssize_t __wrap_write(int fd, const void *buf, size_t count)
{
    static unsigned seen;
    if (fd != STDOUT_FILENO)
        return __real_write(fd, buf, count);
    ++seen;
    fprintf(stderr, "write %u %zu\n", seen, count);
    const char *fault = getenv("DUNIT_WORKLOAD_TEST_WRITE");
    if (fault && strcmp(fault, "error") == 0 && seen == 1) {
        errno = EIO;
        return -1;
    }
    if (fault && ((strcmp(fault, "short-first") == 0 && seen == 1)
                  || (strcmp(fault, "short-second") == 0 && seen == 2)))
        return __real_write(fd, buf, count - 1);
    return __real_write(fd, buf, count);
}
"""


def run(command, **kwargs):
    return subprocess.run(command, check=True, **kwargs)


def verify(executable, mode, fault=None):
    records = [f"{PREFIX} {mode}{BRIDGE}".encode()]
    if mode.endswith("-filesystem"):
        records += [f"{PREFIX} {mode}{FILES}".encode()]
    env = dict(os.environ)
    env.pop("DUNIT_WORKLOAD_TEST_WRITE", None)
    if fault:
        env["DUNIT_WORKLOAD_TEST_WRITE"] = fault
    proc = subprocess.run([executable], env=env, capture_output=True, timeout=30)
    attempted = 1 if fault in ("short-first", "error") else len(records)
    trace = b"".join(f"write {n} {len(record)}\n".encode()
                     for n, record in enumerate(records[:attempted], 1))
    assert proc.stderr == trace, (mode, fault, proc.stderr, trace)
    if fault:
        assert proc.returncode == 1, (mode, fault, proc.returncode, proc.stdout)
        label = "filesystem" if fault == "short-second" else "synchronization"
        fail = f"{PREFIX} FAIL write {label} result mode={mode}\n".encode()
        previous = records[0] if fault == "short-second" else b""
        partial = records[attempted - 1][:-1] if fault.startswith("short-") else b""
        assert proc.stdout == previous + partial + fail, (mode, fault, proc.stdout)
    else:
        assert proc.returncode == 0 and proc.stdout == b"".join(records), (mode, proc.stdout)
    print(mode, fault or "success", "PASS", trace.decode().splitlines())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cmake", default="cmake")
    parser.add_argument("--cc", default="cc")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dunit-stdout-host-") as temporary:
        base = Path(temporary)
        wrapper = base / "wrap.c"
        wrapper.write_text(WRAPPER, encoding="ascii")
        obj = base / "wrap.o"
        run([args.cc, "-std=c17", "-Wall", "-Wextra", "-Werror", "-c", wrapper, "-o", obj])
        for mode, fs, literal in (("static", "ON", "static-filesystem"),
                                  ("dynamic", "OFF", "dynamic"),
                                  ("dynamic", "ON", "dynamic-filesystem")):
            build = base / literal
            run([args.cmake, "-S", FIXTURE, "-B", build, "-G", "Ninja",
                 "-DCMAKE_BUILD_TYPE=Release", "-DDUNIT_WORKLOAD_HOST_CONTROL=ON",
                 f"-DDUNIT_RUNTIME_MODE={mode}", f"-DDUNIT_WORKLOAD_FILESYSTEM={fs}",
                 f'-DCMAKE_EXE_LINKER_FLAGS=-Wl,--wrap=write "{obj}"'])
            run([args.cmake, "--build", build, "--parallel", "1"])
            exe = build / "cpp20_runtime_workload"
            for fault in (None, "short-first", "error"):
                verify(exe, literal, fault)
            if fs == "ON":
                verify(exe, literal, "short-second")


if __name__ == "__main__":
    main()
