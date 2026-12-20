#!/usr/bin/env python3
"""Exercise the installed dynamic test's fault attribution and fixture separation."""

from pathlib import Path
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from test_installed_system_ldso import (
    BIN, CASES, CHECKER_PATH, DEP, EXEC, LOADER, MARK, MISSING_NEEDED, PAYLOADS, PIE, RELRO_READ, SYS_LIB,
    check_addon_plan, missing_needed_status, overlay_runtime, relro_fault_status,
)


class RelroFaultProof(unittest.TestCase):
    intent = MARK + "expected RELRO fault child pid=41\n"
    fault = "[USER-FAULT] pid=41 reason=page-fault rip=0x1000 rsp=0x2000 addr=0x3000 err=0x7\n"

    def test_exact_intended_present_page_write_fault(self):
        relro_fault_status(self.intent + self.fault, False)
        relro_fault_status(self.fault + self.intent, False)
        relro_fault_status(self.intent + self.fault + self.intent, False)

    def test_exact_kvm_interleave_preserves_the_full_fault_record(self):
        relay = "[STDOUT] " + RELRO_READ + "\n"
        first, rest = self.fault.split("rip=0x")
        spliced = first + "rip=0x" + relay + rest
        relro_fault_status(self.intent + spliced, False)
        relro_fault_status(self.intent + spliced.replace("\n", "\r\n"), False)
        for malformed in (spliced.replace(RELRO_READ, "unrelated"),
                          spliced.replace("[STDOUT]", "[STDERR]"),
                          spliced.replace(relay, relay + relay),
                          spliced.replace(relay, "\n" + relay),
                          spliced.replace("rsp=0x2000 ", ""),
                          spliced.replace("addr=0x3000", "addr=0x"),
                          spliced.replace("err=0x7", "err=0x6"), spliced + self.fault,
                          spliced.replace("pid=41", "pid=42")):
            with self.subTest(malformed=malformed), self.assertRaises(RuntimeError):
                relro_fault_status(self.intent + malformed, False)

    def test_missing_different_or_extra_fault_cannot_pass(self):
        for output in (self.intent, self.fault, self.intent + self.fault * 2,
                       self.intent + self.fault + self.intent.replace("pid=41", "pid=42"),
                       self.intent + self.fault.replace("pid=41", "pid=42"),
                       self.intent + self.fault.replace("err=0x7", "err=0x6"),
                       self.intent + self.fault.replace("page-fault", "invalid-opcode")):
            with self.subTest(output=output), self.assertRaises(RuntimeError):
                relro_fault_status(output, False)

    def test_missing_library_scene_allows_no_guest_fault(self):
        relro_fault_status("ordinary loader diagnostic and static calc output", True)
        for output in (self.intent, self.fault):
            with self.subTest(output=output), self.assertRaises(RuntimeError):
                relro_fault_status(output, True)


class MissingNeededProof(unittest.TestCase):
    failure = f"[STDERR] Error loading shared library {DEP}: No such file or directory"
    needed = f" (needed by {BIN + PIE})"
    fragmented = failure + f"\n[STDERR]  (needed by \n[STDERR] {BIN + PIE})\n"
    child_exit = "[STDOUT] " + MISSING_NEEDED + "\n"

    def test_exact_loader_diagnostic_with_or_without_stderr_fragments(self):
        for diagnostic in (self.failure + self.needed + "\n",
                           self.failure + "\n[STDERR] " + self.needed + "\n",
                           self.fragmented, self.fragmented.replace("\n", "\r\n")):
            with self.subTest(diagnostic=diagnostic):
                missing_needed_status(diagnostic + self.child_exit)
        # PTY relay may split or repeat; it cannot provide the authoritative error.
        relay = (self.failure + self.needed + "\n").replace("[STDERR]", "[STDOUT]")
        missing_needed_status(self.fragmented + relay + self.child_exit)

    def test_observed_kvm_mirror_may_interleave_only_an_already_observed_prefix(self):
        mirror = self.failure.replace("[STDERR]", "[STDOUT]") + " (needed by \n"
        final = f"[STDERR] {BIN + PIE})\n"
        prelude = self.fragmented.removesuffix(final)
        exit_witness = f"[STDOUT] {BIN + PIE})\n" + self.child_exit
        missing_needed_status(prelude + mirror + final + exit_witness)
        for stray in ("[STDOUT] unrelated\n",
                      mirror.replace(DEP, "libsomething.so"),
                      mirror.rstrip("\n") + BIN + PIE + ")\n",  # STDOUT gets ahead of STDERR
                      mirror + mirror, "[STDERR] unrelated\n"):
            with self.subTest(stray=stray), self.assertRaises(RuntimeError):
                missing_needed_status(prelude + stray + final + exit_witness)
        with self.assertRaises(RuntimeError):
            missing_needed_status(prelude + mirror + exit_witness)  # STDOUT cannot finish the diagnostic.

    def test_wrong_truncated_interleaved_or_unordered_evidence_rejects(self):
        full = self.fragmented + self.child_exit
        for output in (full.replace(DEP, "libsomething.so"),
                       full.replace(BIN + PIE, BIN + EXEC),
                       full.replace("No such file or directory", "Permission denied"),
                       full.replace("[STDERR]  (needed by ", "[STDOUT]  (needed by "),
                       full.replace("[STDERR] /apps", "[INFO] unrelated\n[STDERR] /apps"),
                       full.replace("exit=127", "exit=126"), self.child_exit + self.fragmented,
                       self.fragmented + full, self.fragmented):
            with self.subTest(output=output), self.assertRaises(RuntimeError):
                missing_needed_status(output)


class FixtureIsolation(unittest.TestCase):
    def test_each_negative_omits_only_its_declared_file_without_changing_stock(self):
        original = {"/system/bin/init": b"production-init", "/system/bin/dsh": b"production-shell"}
        dynamic = {path: name.encode() for path, name in PAYLOADS.items()}
        merged = {**original, **dynamic}
        baseline = SimpleNamespace(system_files=merged, executables=frozenset(original) | {BIN + PIE, BIN + EXEC, SYS_LIB + LOADER},
                                   system_directories=("/system/lib", "/persist"))
        bounds = (200, 4096)
        disk = Path("a-private-fixture.img")
        for case, omitted in (("run", None), ("missing-needed", SYS_LIB + DEP),
                              ("missing-interp", SYS_LIB + LOADER)):
            with self.subTest(case=case), patch("test_installed_system_ldso.format_dunitfs") as formatter:
                self.assertEqual(CASES[case][0], omitted)
                overlay_runtime(disk, bounds, baseline, b"checker", omitted)
                expected = {**original, **dynamic, CHECKER_PATH: b"checker"}
                if omitted:
                    del expected[omitted]
                formatter.assert_called_once_with(disk, *bounds, expected, directories=baseline.system_directories,
                                                  executables=baseline.executables | {CHECKER_PATH})
                self.assertEqual(baseline.system_files, merged)


    def test_only_the_six_dynamic_artifacts_extend_stock_system(self):
        stock = SimpleNamespace(system_files={"/system/bin/init": b"init"},
                                executables={"/system/bin/init"}, system_directories=("/system/lib",),
                                data_directories=("/persist",), rescue_archive=b"independent rescue")
        dynamic = {path: name.encode() for path, name in PAYLOADS.items()}
        shipped = SimpleNamespace(**{**vars(stock), "system_files": {**stock.system_files, **dynamic},
                                     "executables": stock.executables | {BIN + PIE, BIN + EXEC, SYS_LIB + LOADER}})
        check_addon_plan(stock, shipped, dynamic)
        for bad in ({"rescue_archive": b"unexpected"}, {"data_directories": ()},
                    {"system_files": {**shipped.system_files, CHECKER_PATH: b"test-only"}}):
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                check_addon_plan(stock, SimpleNamespace(**{**vars(shipped), **bad}), dynamic)


if __name__ == "__main__":
    unittest.main()
