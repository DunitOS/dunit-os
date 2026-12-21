#!/usr/bin/env python3
"""Normal synthetic records check the scope of the SDK CI failure report."""
import contextlib
import io
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch

import report_native_c_sdk_failure as report
from pack_initrd import pack

LOAD = "[EXEC] loading /system/bin/tcc"
FAULT = "[USER-FAULT] pid=7 reason=invalid-opcode rip=0x401000 rsp=0x7fffffffe000 err=0x0"
EXIT = "[EXEC] /system/bin/tcc killed by invalid opcode"
LAUNCH = (f"[qemu_test] launch: qemu-system-x86_64 -cdrom {(report.BUILD / 'microkernel.iso').resolve()}"
          " -serial file:/private/serial.log -machine q35,accel=tcg")


def static_elf() -> bytes:
    ident = b"\x7fELF\x02\x01\x01" + bytes(9)
    header = struct.pack("<HHIQQQIHHHHHH", 2, 62, 1, 0x401000, 64, 0, 0, 64, 56, 2, 64, 0, 0)
    load = struct.pack("<IIQQQQQQ", 1, 5, 176, 0x401000, 0, 24, 32, 1)
    stack = struct.pack("<IIQQQQQQ", 0x6474E551, 6, 0, 0, 0, 0, 0, 1)
    return ident + header + load + stack + b"\x90" * 23 + b"\xc3" + b"not executable"


class NativeSdkFailureReport(unittest.TestCase):
    def test_selects_only_unique_fault_attributed_to_tcc(self):
        self.assertEqual(report.tcc_sigill([LOAD, "[ELF-TEST] userspace app started", FAULT, EXIT]), 0x401000)
        for lines in (
            [LOAD, FAULT], [FAULT, LOAD, EXIT], [LOAD, FAULT, FAULT, EXIT],
            [LOAD, FAULT, "[EXEC] loading /app/other", EXIT],
            [LOAD, FAULT.replace("err=0x0", "err=0x7"), EXIT],
            [LOAD, FAULT, EXIT, LOAD, FAULT, EXIT],
            [LOAD, FAULT.replace("invalid-opcode", "page-fault"), EXIT],
            [LOAD, FAULT, EXIT.replace("/system/bin/tcc", "/app/other")],
        ):
            with self.subTest(lines=lines):
                self.assertIsNone(report.tcc_sigill(lines))

    def test_provenance_is_structured_and_never_echoes_the_launch_paths(self):
        self.assertEqual(report.qemu_mode([LAUNCH]), "machine=q35 accel=tcg cpu=default")
        kvm = LAUNCH.replace("accel=tcg", "accel=kvm") + " -cpu host"
        self.assertEqual(report.qemu_mode([kvm]), "machine=q35 accel=kvm cpu=host")
        self.assertIsNone(report.qemu_mode([LAUNCH + " -cpu /private/value"]))
        self.assertIsNone(report.qemu_mode([LAUNCH, LAUNCH]))
        self.assertIsNone(report.qemu_mode([LAUNCH + " -machine q35,accel=kvm"]))
        self.assertIsNone(report.qemu_mode([LAUNCH.replace("/microkernel.iso", "/private/unrelated.iso")]))

    def test_instruction_window_is_sized_to_the_actual_file_backed_rx_segment(self):
        elf = static_elf()
        self.assertEqual(report.executable_window(elf, 0x401000), b"\x90" * 16)
        self.assertEqual(report.executable_window(elf, 0x401017), b"\xc3")
        self.assertIsNone(report.executable_window(elf, 0x401018))
        self.assertIsNone(report.executable_window(elf, 0x400000))

    def test_sealed_full_archive_member_is_selected_not_host_or_other_image(self):
        with tempfile.TemporaryDirectory() as directory:
            scratch = Path(directory)
            elf = static_elf()
            def extract(args, **_):
                self.assertEqual(args[-3:-1], ["-extract", "/boot/root-archive.bin"])
                archive = pack([
                    ("/system/share/dunit-image.json", profile),
                    ("/system/bin/tcc", elf),
                    ("/app/tcc", b"not the compiler"),
                ])
                Path(args[-1]).write_bytes(archive)

            profile = b'{"name":"full"}'
            with patch.object(report.subprocess, "run", side_effect=extract):
                self.assertEqual(report.packaged_tcc(Path("test.iso"), scratch), elf)
                for profile in (b'{"name":"dwm"}', b'[]'):
                    with self.assertRaises(ValueError):
                        report.packaged_tcc(Path("test.iso"), scratch)

    def test_main_omits_raw_logs_and_disassembly_without_a_qualified_rip(self):
        with tempfile.TemporaryDirectory() as directory:
            workdir = Path(directory)
            (workdir / "harness.log").write_text(LAUNCH)
            serial = workdir / "qemu-serial.full.log"
            serial.write_text(f"private serial text\n{LOAD}\n{FAULT}\n")
            buffer = io.StringIO()
            with (patch.object(report, "WORKDIR", workdir),
                  patch.object(report, "packaged_tcc", return_value=static_elf()),
                  patch.object(report, "probe", return_value="") as probe,
                  contextlib.redirect_stdout(buffer)):
                report.main()
                self.assertNotIn("objdump", [call.args[0][0] for call in probe.call_args_list])
            text = buffer.getvalue()
            self.assertIn("Packaged TCC:", text)
            self.assertIn("No unique TCC invalid-opcode record", text)
            self.assertNotIn("private", text)
            self.assertNotIn(FAULT, text)


    def test_early_failure_does_not_inspect_any_stale_iso(self):
        with (tempfile.TemporaryDirectory() as directory, contextlib.redirect_stdout(io.StringIO()) as buffer,
              patch.object(report, "probe", return_value=""), patch.object(report, "packaged_tcc") as extract):
            with patch.object(report, "WORKDIR", Path(directory)):
                report.main()
            extract.assert_not_called()
            self.assertIn("No matching SDK ISO launch recorded", buffer.getvalue())

    def test_main_prints_only_selected_elf_and_bounded_instruction_records(self):
        with tempfile.TemporaryDirectory() as directory:
            workdir = Path(directory)
            (workdir / "harness.log").write_text(LAUNCH)
            (workdir / "qemu-serial.full.log").write_text(f"{LOAD}\n{FAULT}\n{EXIT}\n")
            buffer = io.StringIO()

            def probe(args, cwd=None):
                if args[0] == "readelf":
                    return "private path\nClass: ELF64\nType: EXEC\nMachine: x86-64\nBuild ID: 123abc\n"
                if args[0] == "objdump":
                    self.assertIn("--adjust-vma=0x401000", args)
                    self.assertEqual((cwd / "pc-window.bin").read_bytes(), b"\x90" * 16)
                    return "private diagnostic\n  401000: 90   nop\n"
                return ""

            with (patch.object(report, "WORKDIR", workdir),
                  patch.object(report, "packaged_tcc", return_value=static_elf()),
                  patch.object(report, "probe", side_effect=probe),
                  contextlib.redirect_stdout(buffer)):
                report.main()
            text = buffer.getvalue()
            self.assertIn("Build ID: 123abc", text)
            self.assertIn("401000: 90   nop", text)
            self.assertNotIn("private", text)
            self.assertNotIn(FAULT, text)


if __name__ == "__main__":
    unittest.main()
