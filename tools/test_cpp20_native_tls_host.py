#!/usr/bin/env python3
"""Check TLS marker inputs, static link proofs and source-level exit traces."""

import json
import errno
import os
import resource
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk/runtime"))
from prepare_native_tls import APP, FIXTURE, MARKERS, require_static_link, require_tls_extent


class NativeTlsHostTests(unittest.TestCase):
    def test_one_nonempty_tls_header(self):
        row = "  TLS  0x004000 0x00401000 0x00401000 0x000000 0x000030 R 0x8\n"
        require_tls_extent(row)
        for malformed in ("", row.replace("000030", "000000"), row + row):
            with self.subTest(malformed=malformed):
                with self.assertRaisesRegex(ValueError, "nonempty PT_TLS"):
                    require_tls_extent(malformed)

    def test_static_link_requires_real_wrapper_and_native_libc_members(self):
        archive = Path("/real runtime/libc++abi.a")
        abi = f"{archive}(cxa_thread_atexit.cpp.o)\n"
        libc = "libc.a(cxa_thread_atexit.lo)\n"
        require_static_link(abi + libc, archive)
        for incomplete in (abi, libc, abi + libc.replace("libc.a", "/host/libc.a")):
            with self.subTest(incomplete=incomplete):
                with self.assertRaisesRegex(ValueError, "both pinned provider members"):
                    require_static_link(incomplete, archive)

    def test_guest_modes_and_fault_policy_are_independent(self):
        data = json.loads(MARKERS.read_text())
        self.assertIn("[TERM-007] Starting main loop", data["required"])
        self.assertIn("[PANIC]", data["forbidden"])
        self.assertIn({"marker": "[USER-FAULT]", "after": "[TERM-007] Starting main loop"},
                      data["forbidden"])
        actions = data["run"]["command_actions"]
        for mode in ("static", "pie"):
            name = f"/app/{APP}_{mode}"
            cmd = f"exec {name} {mode}"
            self.assertIn(cmd, data["run"]["cmd"])
            self.assertIn({"wait_marker": f"[EXEC] {name} returned code=0"}, actions[cmd])
            self.assertIn({"wait_marker": "[PROCESS-RUN] VFS handles clean"}, actions[cmd])

    def test_terminal_basename_does_not_become_a_relative_spawn_path(self):
        # The Dunit Terminal passes a basename as argv[0]. Observe the real
        # fixture argument via a host-only failing spawn interceptor rather
        # than writing /app or starting a target process on the host.
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp)
            executable = path / "tls"
            spawn = path / "spawn.cpp"
            spawn.write_text("""#include <errno.h>
#include <spawn.h>
#include <stdio.h>
extern "C" int __wrap_posix_spawn(pid_t *, const char *path, const posix_spawn_file_actions_t *,
                                  const posix_spawnattr_t *, char *const[], char *const[]) {
    fprintf(stderr, "host observed spawn path=%s\\n", path);
    return ENOENT;
}
""")
            subprocess.run(["c++", "-std=c++20", "-Wall", "-Wextra", "-Werror", "-pthread",
                            FIXTURE / "main.cpp", FIXTURE / "tls.cpp", spawn,
                            "-Wl,--wrap=posix_spawn", "-o", executable], check=True)
            for mode in ("static", "pie"):
                with self.subTest(mode=mode):
                    basename = f"{APP}_{mode}"
                    result = subprocess.run([basename, mode], executable=executable, cwd=path,
                                            capture_output=True, text=True, timeout=8)
                    self.assertEqual(result.returncode, 93)
                    self.assertEqual(result.stderr, f"host observed spawn path=/app/{basename}\n"
                                                    "[CPP20-NATIVE-TLS] FAIL spawn case=return "
                                                    f"path=/app/{basename} errno={errno.ENOENT}\n")

    def test_standard_exit_child_traces_on_the_host_abi(self):
        # This checks that the fixture observes actual destructor and status
        # differences. Worker and DSO behavior must be qualified on Dunit.
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp)
            executable = path / "tls"
            subprocess.run(["c++", "-std=c++20", "-Wall", "-Wextra", "-Werror", "-pthread",
                            FIXTURE / "main.cpp", FIXTURE / "tls.cpp", "-o", executable], check=True)
            def without_core_dump():
                resource.setrlimit(resource.RLIMIT_CORE, (0, 0))

            for mode, status, trace in (("return", 0, b"DMGEX"), ("exit", 23, b"DMGEX"),
                                        ("fast", 37, b"F"), ("quick", 38, b"qQ"),
                                        ("abort", -signal.SIGABRT, b"!")):
                with self.subTest(mode=mode):
                    reader, writer = os.pipe()
                    try:
                        result = subprocess.run([executable, mode, str(writer)], cwd=path,
                                                pass_fds=(writer,), timeout=8,
                                                preexec_fn=without_core_dump)
                        self.assertEqual(result.returncode, status)
                        os.close(writer)
                        writer = -1
                        self.assertEqual(os.read(reader, 32), trace)
                    finally:
                        os.close(reader)
                        if writer >= 0:
                            os.close(writer)


if __name__ == "__main__":
    unittest.main()
