#!/usr/bin/env python3
"""Compile the actual Rust-owned entry bodies and verify the legacy machine ABI.

The digests are the .text bytes of the immediately previous NASM objects,
assembled with `nasm -f elf64` from the last C-free HAL baseline. No parallel
assembler implementation remains. Both external relocations were PC32 and
are now PLT32, with the same offsets/symbols/addends (resolved directly in the
statically linked kernel). Also independently decode every ISR push and jump.
"""
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest
from dunit_cli import ROOT

ARCH = ROOT / "kernel/src/arch/x86_64"
EXPECTED_CTX = "e01831568278fadf9bfc194130b9af8d9dd15b9475017d2cd3fde25bd5cf1080"
EXPECTED_ISR = "603cc259c6177b93f7aa7ab198eb406a40be77ff312cfc6af0f56c82deba02ef"
EXPECTED_COMMON = "157179d8bc6dd57fc8a3e50c8145e5978b6d3c772e7e71719511e7f9b828efc0"
# Preserve EXACT prior vector policy, not a speculative CPU-feature change.
ERROR_VECTORS = {8, 10, 11, 12, 13, 14, 17, 30}


def run(*args):
    return subprocess.check_output(args, text=True)


def actual_struct(path, name):
    source = (ROOT / path).read_text()
    start = source.index(f"pub struct {name} {{")
    end = source.index("\n}", start) + len("\n}")
    return "#[repr(C)]\n" + source[start:end]


def fixture():
    context = actual_struct("kernel/src/arch/x86_64/user_context.rs", "CpuContext")
    frame = actual_struct("kernel/src/arch/x86_64/user_context.rs", "InterruptFrame")
    # Use the actual production constant expression and generated record, not
    # a fabricated test offset. Both kernel structs' real fields are compiled.
    source = (ARCH / "cpu_local.rs").read_text()
    offset = re.search(r"pub\(super\) const USER_FPU_STATE_OFFSET[^;]+;", source).group()
    return f'''#![no_std]
#![allow(dead_code)]
mod process {{{context}}}
mod interrupts {{{frame}}}
mod arch {{
    mod cpu_local {{include!("{ARCH}/cpu_local_layout.rs"); {offset}}}
    #[path="{ARCH}/context_entry.rs"] mod context_entry;
    #[path="{ARCH}/interrupt_entry.rs"] mod interrupt_entry;
}}
'''


class X86Entries(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.tmp.cleanup)
        folder = Path(cls.tmp.name)
        source = folder / "entry_fixture.rs"
        source.write_text(fixture())
        cls.obj = folder / "entry.o"
        subprocess.run([os.environ.get("RUSTC", "rustc"), "--edition=2021", "--crate-type=lib",
                        "--emit=obj", str(source), "-o", str(cls.obj)], check=True)
        cls.sections = {}
        for name, section in (("ctx", ".text.hal_context_switch"), ("isr", ".text.hal_interrupts")):
            path = folder / name
            subprocess.run(["objcopy", "-O", "binary", f"--only-section={section}",
                            str(cls.obj), str(path)], check=True)
            cls.sections[name] = path.read_bytes()
        cls.symbols = {}
        for line in run("nm", "-S", "--defined-only", str(cls.obj)).splitlines():
            fields = line.split()
            if len(fields) == 4:
                offset, size, kind, name = fields
                cls.symbols[name] = (int(offset, 16), int(size, 16), kind)

    def test_context_switch_identical_to_previous_machine_code(self):
        self.assertEqual(self.symbols["switch_context_asm"], (0, 164, "T"))
        self.assertEqual(hashlib.sha256(self.sections["ctx"]).hexdigest(), EXPECTED_CTX)

    def test_all_vectors_and_common_stub_identical(self):
        code = self.sections["isr"]
        target, size, kind = self.symbols["isr_common_stub"]
        self.assertEqual((target, size, kind), (2627, 195, "t"))
        self.assertEqual(hashlib.sha256(code).hexdigest(), EXPECTED_ISR)
        self.assertEqual(hashlib.sha256(code[target:target+size]).hexdigest(), EXPECTED_COMMON)
        for vector in range(256):
            start, size, kind = self.symbols[f"isr{vector}"]
            self.assertEqual(kind, "T")
            pos = start
            values = []
            while code[pos] in (0x6a, 0x68):
                width = 1 if code[pos] == 0x6a else 4
                values.append(int.from_bytes(code[pos+1:pos+1+width], "little", signed=True))
                pos += 1 + width
            self.assertEqual(values, [vector] if vector in ERROR_VECTORS else [0, vector], vector)
            self.assertIn(code[pos], (0xeb, 0xe9), vector)
            width = 1 if code[pos] == 0xeb else 4
            jump = int.from_bytes(code[pos+1:pos+1+width], "little", signed=True)
            self.assertEqual(pos+1+width, start+size, vector)
            self.assertEqual(pos+1+width+jump, target, vector)

    def test_static_irq_and_escape_relocations(self):
        relocations = run("readelf", "-rW", str(self.obj))
        matches = re.findall(r"^([0-9a-f]+)\s+[0-9a-f]+\s+R_X86_64_(?:PLT32|PC32)\s+[0-9a-f]+\s+(\w+)\s+- 4$",
                             relocations, re.MULTILINE)
        self.assertEqual([(int(offset, 16), symbol) for offset, symbol in matches],
                         [(0xaba, "interrupt_handler"), (0xb02, "syscall_escape_user_fault")])


if __name__ == "__main__":
    unittest.main()
