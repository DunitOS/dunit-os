#!/usr/bin/env python3
"""Host regressions for the kernel's exact program-header table contract.

Optional --native-elf and --native-rejected arguments exercise real native
linker-produced files (including a known guest rejection) without executing or
changing them. Only in-memory test copies of headers are deliberately malformed.
"""
import argparse
from pathlib import Path
import struct
import subprocess
import sys
import unittest

from check_userspace_elf import check, InvalidElf


PH = struct.Struct("<IIQQQQQQ")
EH = struct.Struct("<HHIQQQIHHHHHH")
PT_LOAD, PT_DYNAMIC, PT_INTERP, PT_PHDR, PT_GNU_STACK = 1, 2, 3, 6, 0x6474e551


def synthetic(*, dynamic=False, declared=True, mapped=True):
    """Sectionless structural fixture; never a guest executable proof."""
    data = bytearray(2048)
    base = 0 if dynamic else 0x400000
    file_offset = 0 if mapped else 512
    load_va = base + file_offset
    rows = [(PT_LOAD, 5, file_offset, load_va, load_va,
             len(data) - file_offset, len(data) - file_offset, 1),
            (PT_GNU_STACK, 6, 0, 0, 0, 0, 0, 16),
            (0, 0, 0, 0, 0, 0, 0, 0)]  # spare in-table header
    if dynamic:
        raw = b"/system/lib/ld-musl-x86_64.so.1\0"
        data[1024:1024 + len(raw)] = raw
        rows += [(PT_INTERP, 4, 1024, base + 1024, 0, len(raw), len(raw), 1),
                 (PT_DYNAMIC, 4, 1152, base + 1152, 0, 16, 16, 8)]
    if declared:
        size = (len(rows) + 1) * PH.size
        rows.append((PT_PHDR, 4, 64, base + 64, base + 64, size, size, 8))
    data[:7] = b"\x7fELF\x02\x01\x01"
    EH.pack_into(data, 16, 3 if dynamic else 2, 62, 1, base + 1536,
                 64, 0, 0, 64, PH.size, len(rows), 0, 0, 0)
    for i, row in enumerate(rows):
        PH.pack_into(data, 64 + i * PH.size, *row)
    return bytes(data)


def headers(data):
    _, _, _, _, off, _, _, _, size, count, *_ = EH.unpack_from(data, 16)
    return [(off + i * size, PH.unpack_from(data, off + i * size)) for i in range(count)]


def corrupt_declared(data):
    """Exact declaration mismatches; keep all bytes outside the header intact."""
    phoff, ph = next((off, ph) for off, ph in headers(data) if ph[0] == PT_PHDR)
    for name, changes, reason in (
        ("stale table size (+one PHDR)", {5: ph[5] + PH.size, 6: ph[6] + PH.size}, "exact program-header table"),
        ("short table size", {5: ph[5] - 1, 6: ph[6] - 1}, "exact program-header table"),
        ("different file offset", {2: ph[2] + 8}, "exact program-header table"),
        ("different memory size", {6: ph[6] + 1}, "exact program-header table"),
        ("different mapped address", {3: ph[3] + 4096}, "file-backed program-header LOAD mapping"),
    ):
        changed = list(ph)
        for field, value in changes.items():
            changed[field] = value
        bad = bytearray(data)
        PH.pack_into(bad, phoff, *changed)
        yield name, bad, reason


class ProgramHeaderTests(unittest.TestCase):
    def test_exact_mapped_table_and_static_fallback(self):
        for dynamic in (False, True):
            for declared in (False, True):
                with self.subTest(dynamic=dynamic, declared=declared):
                    self.assertEqual(check(synthetic(dynamic=dynamic, declared=declared),
                                           allow_dynamic=dynamic)["loads"], 1)
        # The kernel can copy an undeclared static table to AT_PHDR on stack.
        self.assertEqual(check(synthetic(declared=False, mapped=False))["loads"], 1)

    def test_inconsistent_declarations(self):
        for dynamic in (False, True):
            for name, bad, reason in corrupt_declared(synthetic(dynamic=dynamic)):
                with self.subTest(dynamic=dynamic, case=name), self.assertRaisesRegex(InvalidElf, reason):
                    check(bad, allow_dynamic=dynamic)

    def test_duplicate_declaration_and_ambiguous_mapping(self):
        data = synthetic()
        spare = next(off for off, ph in headers(data) if ph[0] == 0)
        ph = next(row for _, row in headers(data) if row[0] == PT_PHDR)
        load = next(row for _, row in headers(data) if row[0] == PT_LOAD)
        bad = bytearray(data)
        PH.pack_into(bad, spare, *ph)
        with self.assertRaisesRegex(InvalidElf, "duplicate PT_PHDR"):
            check(bad)
        bad = bytearray(data)
        second = list(load)
        second[3] += 0x10000
        PH.pack_into(bad, spare, *second)
        with self.assertRaisesRegex(InvalidElf, "ambiguous program-header LOAD mappings"):
            check(bad)
        # Duplicate file-backed coverage at the same address is not ambiguous.
        PH.pack_into(bad, spare, *load)
        self.assertEqual(check(bad)["loads"], 2)

    def test_declared_but_unmapped_or_partially_backed_table(self):
        for dynamic in (False, True):
            with self.subTest(dynamic=dynamic), self.assertRaisesRegex(InvalidElf, "file-backed program-header LOAD mapping"):
                check(synthetic(dynamic=dynamic, mapped=False), allow_dynamic=dynamic)
        # Remove one byte of table coverage but keep a separate file-backed
        # executable entry LOAD. Both headers remain individually in bounds.
        bad = bytearray(synthetic())
        load_off, load = next((off, row) for off, row in headers(bad) if row[0] == PT_LOAD)
        spare = next(off for off, row in headers(bad) if row[0] == 0)
        table_size = len(headers(bad)) * PH.size
        short = list(load)
        short[5] = short[6] = 64 + table_size - 1
        PH.pack_into(bad, load_off, *short)
        PH.pack_into(bad, spare, PT_LOAD, 5, 512, 0x400200, 0, 1536, 1536, 1)
        with self.assertRaisesRegex(InvalidElf, "file-backed program-header LOAD mapping"):
            check(bad)

    def test_interpreted_executable_requires_mapped_table(self):
        with self.assertRaisesRegex(InvalidElf, "interpreted executable has no mapped"):
            check(synthetic(dynamic=True, declared=False, mapped=False), allow_dynamic=True)

    def test_kernel_program_header_alignment_and_count(self):
        bad = bytearray(synthetic())
        struct.pack_into("<Q", bad, 32, 65)
        with self.assertRaisesRegex(InvalidElf, "alignment or count"):
            check(bad)
        bad = bytearray(synthetic())
        bad.extend(bytes(257 * PH.size))
        struct.pack_into("<H", bad, 56, 257)
        with self.assertRaisesRegex(InvalidElf, "alignment or count"):
            check(bad)


class RealNativeTests(unittest.TestCase):
    valid = []
    rejected = []
    oracle = None

    def compare_kernel(self, data, accepted):
        if self.oracle is None:
            return
        result = subprocess.run([str(self.oracle.resolve())], input=data, capture_output=True)
        self.assertEqual(result.returncode, 0 if accepted else 1,
                         result.stdout.decode(errors="replace") + result.stderr.decode(errors="replace"))
        if not accepted:
            self.assertIn(b"InvalidProgramHeader", result.stderr)

    def test_actual_linked_native_images_and_mutations(self):
        if not self.valid:
            self.skipTest("provide --native-elf for actual native ELF controls")
        for path in self.valid:
            with self.subTest(path=path):
                data = path.read_bytes()
                dynamic = EH.unpack_from(data, 16)[0] == 3 or any(ph[0] == PT_INTERP for _, ph in headers(data))
                check(data, allow_dynamic=dynamic)
                self.compare_kernel(data, True)
                for name, bad, reason in corrupt_declared(data):
                    with self.subTest(case=name):
                        with self.assertRaisesRegex(InvalidElf, reason):
                            check(bad, allow_dynamic=dynamic)
                        self.compare_kernel(bad, False)
                self.assertEqual(path.read_bytes(), data)

    def test_actual_kernel_rejected_image(self):
        if not self.rejected:
            self.skipTest("provide --native-rejected for a retained kernel-rejected ELF")
        for path in self.rejected:
            with self.subTest(path=path):
                data = path.read_bytes()
                with self.assertRaisesRegex(InvalidElf, "PT_PHDR"):
                    check(data, allow_dynamic=True)
                self.compare_kernel(data, False)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument("--native-elf", action="append", type=Path, default=[])
    parser.add_argument("--native-rejected", action="append", type=Path, default=[])
    parser.add_argument("--kernel-oracle", type=Path)
    args, unittest_args = parser.parse_known_args()
    RealNativeTests.valid = args.native_elf
    RealNativeTests.rejected = args.native_rejected
    RealNativeTests.oracle = args.kernel_oracle
    unittest.main(argv=[sys.argv[0], *unittest_args])
