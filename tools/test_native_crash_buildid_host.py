#!/usr/bin/env python3
"""Check bounded artifact attribution and kernel/user separation without a guest."""

from pathlib import Path
import struct
import tempfile
import unittest

import report_native_crash_buildid as report


PIE_ID = "c1" * 20
DSO_ID = "e2" * 20
READY = "root@dunit:~# " + report.READY
PIE_BIAS, DSO_BIAS = 0x400000, 0x700000
RECOVERY = (report.RECOVERY_START, report.RECOVERY_EXIT, report.CLEAN)


def native_elf(id_hex):
    ident = b"\x7fELF\x02\x01\x01" + bytes(9)
    hdr = struct.pack("<HHIQQQIHHHHHH", 3, 62, 1, 0x1100, 64, 0, 0, 64, 56, 3, 64, 0, 0)
    note = struct.pack("<III", 4, 20, 3) + b"GNU\0" + bytes.fromhex(id_hex)
    program_header = struct.Struct("<IIQQQQQQ")
    load = program_header.pack(1, 5, 0, 0x1000, 0, 512, 512, 4096)
    stack = program_header.pack(0x6474e551, 6, 0, 0, 0, 0, 0, 0)
    metadata = program_header.pack(4, 4, 256, 0x1100, 0, len(note), len(note), 4)
    return (ident + hdr + load + stack + metadata).ljust(256, b"\0") + note + bytes(256 - len(note))


def witness(mode, pid):
    base = PIE_BIAS if mode == "pie" else DSO_BIAS
    module = (f"[STDOUT] [CRASH-ID-PROBE] pid={pid} mode={mode} "
              f"pie={PIE_ID}@{PIE_BIAS:#x} dso={DSO_ID}@{DSO_BIAS:#x}")
    failure = (f"[USER-FAULT] pid={pid} reason=invalid-opcode "
               f"rip={base + 0x1110:#x} rsp=0x7fffffffe000 err=0x0")
    # Print ordering between the kernel fault and console draining stdout
    # is intentionally different across the two otherwise identical cases.
    inner = (module, failure) if mode == "pie" else (failure, module)
    return [report.START, *inner, report.EXIT, report.CLEAN]


def log(*lines):
    return ("\n".join(lines) + "\n").encode()


class NativeCrashRecords(unittest.TestCase):
    def setUp(self):
        self.pie = witness("pie", 3)
        self.dso = witness("dso", 4)
        self.elf = native_elf(PIE_ID)
        self.images = {"pie": report.inspect_elf(self.elf), "dso": report.inspect_elf(native_elf(DSO_ID))}

    def test_exact_native_build_ids_and_file_backed_relative_pc(self):
        records = report.resolve_cases(log(READY, *self.pie, *self.dso, *RECOVERY), self.images)
        self.assertEqual([r["module"] for r in records], ["dso", "pie"])
        self.assertEqual([r["elf_virtual_address"] for r in records], ["0x1110", "0x1110"])
        self.assertNotIn(str(PIE_BIAS), str(records))

    def test_bad_pid_or_log_scope_never_matches(self):
        invalid = (
            [*self.pie[:-1], *self.dso],
            [*self.pie, self.dso[1], *self.dso],
            [*self.pie[:2], self.pie[2].replace("pid=3", "pid=4"), *self.pie[3:], *self.dso],
            [*self.pie[:2], "[STDOUT] " + self.pie[2], *self.pie[3:], *self.dso],
            [*self.pie[:3], "[STDOUT] " + self.pie[3], *self.pie[4:], *self.dso],
            [*self.pie, *self.pie],
            [*self.pie, *self.dso, self.pie[2]],
        )
        for lines in invalid:
            with self.subTest(lines=lines), self.assertRaises(ValueError):
                report.parse_log(log(READY, *lines, *RECOVERY))

    def test_wrong_elf_id_wrong_range_and_cross_matched_fault_fail_closed(self):
        invalid = (
            self.pie[1].replace(PIE_ID, "a0" * 20),
            self.pie[1].replace(f"{DSO_BIAS:#x}", f"{PIE_BIAS:#x}"),
        )
        for replacement in invalid:
            with self.subTest(replacement=replacement), self.assertRaises(ValueError):
                report.resolve_cases(log(READY, self.pie[0], replacement, *self.pie[2:], *self.dso, *RECOVERY), self.images)
        for pc in (PIE_BIAS + 0x1200, DSO_BIAS + 0x1110):
            changed = self.pie[2].replace(f"{PIE_BIAS + 0x1110:#x}", f"{pc:#x}")
            with self.subTest(pc=pc), self.assertRaises(ValueError):
                report.resolve_cases(log(READY, *self.pie[:2], changed, *self.pie[3:], *self.dso, *RECOVERY), self.images)

    def test_recovery_must_run_after_both_faults_and_exit_cleanly(self):
        for rest in ((), RECOVERY[:-1], (RECOVERY[0], RECOVERY[2]),
                     (RECOVERY[0], "[STDOUT] " + RECOVERY[1], RECOVERY[2])):
            with self.subTest(rest=rest), self.assertRaisesRegex(ValueError, "recovery"):
                report.parse_log(log(READY, *self.pie, *self.dso, *rest))

    def test_rejects_malformed_or_unmapped_note(self):
        for offset, value in ((64 + 56 * 2 + 16, 0x4000), (256, 0xffffffff), (260, 8), (264, 0)):
            mutated = bytearray(self.elf)
            struct.pack_into("<I", mutated, offset, value)
            with self.subTest(offset=offset), self.assertRaises(ValueError):
                report.inspect_elf(mutated)

    def test_report_inputs_are_bounded(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "serial"
            path.write_bytes(b"0123456789")
            self.assertEqual(report.read_bounded(path, 10), b"0123456789")
            with self.assertRaisesRegex(ValueError, "exceeds bounded"):
                report.read_bounded(path, 9)


if __name__ == "__main__":
    unittest.main()
