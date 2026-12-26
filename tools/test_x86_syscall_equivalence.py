#!/usr/bin/env python3
"""Both real Rust syscall variants must match the final NASM baseline bytes.

The baseline was freshly assembled with NASM, with and without
-DSYSCALL_IRQ_PROBE. Compare the entire machine code and magic rodata, each
exported symbol offset, and every relocation (direct static branch vs NASM
PC32 is the only object-format distinction).
"""
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest
from test_x86_entry_equivalence import ROOT, ARCH, actual_struct, run

PROD_SHA = "ab29a863d707c3ffb6189a446ed6e154bbd757dd8799c9ae4a9882b77939ee1b"
SMOKE_SHA = "045d2d7353c2ee78ec843bffac31bd1b71ef654a157f3dbb7292a27ddfc88ac7"
RODATA_SHA = "135a1c9faef2230ea99ebd73da578d402d98fbe9f70daf023965839d50b19914"
SYMBOLS = {
    "syscall_entry": 0x0, "set_user_fpu_state": 0x1a3, "set_fs_base": 0x1ad,
    "get_fs_base": 0x1bf, "syscall_init": 0x1ce,
    "syscall_set_kernel_stack_top": 0x211, "syscall_reset_kernel_stack": 0x21f,
    "syscall_get_escape_kernel_rsp": 0x22d, "syscall_get_escape_active": 0x237,
    "syscall_get_user_rsp": 0x241, "syscall_restore_escape_state": 0x24b,
    "syscall_capture_user_context": 0x25e, "syscall_restart_user_context": 0x345,
    "syscall_escape_user_fault": 0x439, "run_user_syscall_smoke": 0x46b,
    "run_user_process": 0x4c1, "run_user_context": 0x529,
}
PROD_RELOCS = [(0xff, "syscall_handler"), (0x109, "syscall_pending_reschedule"),
               (0x11b, "syscall_return_boundary"), (0x126, "syscall_pending_reschedule"),
               (0x148, ".rodata.hal_syscalls")]
SMOKE_RELOCS = [(0x2c, "syscall_irq_probe_number"), (0x35, "syscall_irq_probe_counter"),
                (0x147, "syscall_irq_probe_counter"), (0x162, "syscall_handler"),
                (0x16c, "syscall_pending_reschedule"), (0x17e, "syscall_return_boundary"),
                (0x197, "syscall_irq_probe_counter"), (0x1a8, "syscall_pending_reschedule"),
                (0x1ca, ".rodata.hal_syscalls"), (0x20c, "syscall_irq_probe_counter"),
                (0x26a, "syscall_irq_probe_counter")]


def fixture():
    context = actual_struct("kernel/src/arch/x86_64/user_context.rs", "CpuContext")
    return f'''#![no_std]
#![allow(dead_code)]
mod process {{{context}}}
mod arch {{
    mod cpu_local {{include!("{ARCH}/cpu_local_layout.rs");}}
    #[path="{ARCH}/syscall_entry.rs"] mod syscall_entry;
}}
'''


class SyscallBytes(unittest.TestCase):
    def check_variant(self, smoke):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            source, obj = folder / "fixture.rs", folder / "syscall.o"
            source.write_text(fixture())
            flags = ["--cfg", 'feature="boot-smoke-tests"'] if smoke else []
            subprocess.run([os.environ.get("RUSTC", "rustc"), "--edition=2021", "--crate-type=lib",
                            "--emit=obj", *flags, str(source), "-o", str(obj)], check=True)
            code, rodata = folder / "code", folder / "rodata"
            for path, section in ((code, ".text.hal_syscalls"), (rodata, ".rodata.hal_syscalls")):
                subprocess.run(["objcopy", "-O", "binary", f"--only-section={section}",
                                str(obj), str(path)], check=True)
            raw = code.read_bytes()
            self.assertEqual(len(raw), 1743 if smoke else 1456)
            self.assertEqual(hashlib.sha256(raw).hexdigest(), SMOKE_SHA if smoke else PROD_SHA)
            self.assertEqual(rodata.read_bytes(), 0x0051595343414C4C.to_bytes(8, "little"))
            self.assertEqual(hashlib.sha256(rodata.read_bytes()).hexdigest(), RODATA_SHA)
            symbols = {name: int(offset, 16) for offset, name in
                       re.findall(r"^([0-9a-f]+) T (\w+)$", run("nm", "-n", str(obj)), re.MULTILINE)}
            expected = dict(SYMBOLS)
            if smoke:
                expected = {name: offset + 0x11f if name != "syscall_entry" else offset
                            for name, offset in SYMBOLS.items()}
                expected["hal_take_syscall_irq_sample"] = 0x29b
            self.assertEqual(symbols, expected)
            relocs = run("readelf", "-rW", str(obj))
            matches = re.findall(r"^([0-9a-f]+)\s+[0-9a-f]+\s+R_X86_64_(PC32|PLT32)\s+[0-9a-f]+\s+([\w.]+)\s+- 4$",
                                 relocs, re.MULTILINE)
            actual = [(int(offset, 16), symbol) for offset, _, symbol in matches]
            self.assertEqual(actual, SMOKE_RELOCS if smoke else PROD_RELOCS)
            for _, kind, symbol in matches:
                if symbol.startswith("syscall_irq_probe_") or symbol.startswith(".rodata"):
                    self.assertEqual(kind, "PC32")

    def test_production_no_probe_identical_to_nasm(self):
        self.check_variant(False)

    def test_irq_probe_variant_identical_to_nasm(self):
        self.check_variant(True)


if __name__ == "__main__":
    unittest.main()
