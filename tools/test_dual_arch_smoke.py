"""Orchestration regressions: no fake boot checks or network dependencies."""
import hashlib
import tempfile
import unittest
from pathlib import Path
from dual_arch_smoke import BOOT_CASES, ROOT, verify_limine_files, verify_result


class DualArchSmoke(unittest.TestCase):
    def test_one_image_and_correct_firmware_contracts(self):
        image = ROOT / "build/private.iso"
        for case in BOOT_CASES:
            with self.subTest(case=case.label):
                command = case.command(ROOT, image, ROOT / "build" / case.label)
                self.assertEqual(command[command.index("--iso")+1], str(image))
                self.assertEqual(command[command.index("--arch")+1], case.architecture)
                self.assertEqual("--uefi" in command, case.firmware == "UEFI")
                if case.architecture == "aarch64":
                    self.assertIn(str(ROOT / "tools/arm64_boot_markers.json"), command)
                    self.assertIn("[Green Tea] DUNITRD1 archive validated; files=7", command)
                    self.assertIn("[ARM-INITRD] shared immutable store: files=7 payload=", command)
                    self.assertIn("[ARM-MEMFS] common root backend: files=7 payload=", command)
                    self.assertIn("[Green Tea] AArch64 archive ELF map/copy/permissions/destroy: images=5", command)
                    self.assertNotIn(str(ROOT / "tools/minimal_markers.json"), command)
                    self.assertIn(f"--qemu-arg=gic-version={case.gic_version}", command)
                    self.assertIn(f"[Green Tea] ARM IRQ armed: GICv{case.gic_version}", command)
                    self.assertIn("[Green Tea] VirtIO PCI read-only discovery: complete=2 inspected=2 total=2", command)
                else:
                    self.assertIn(str(ROOT / "tools/minimal_markers.json"), command)
                    self.assertIn(f"[BOOT] firmware={case.firmware}", command)

    def test_fail_closed_on_unverified_or_wrong_iso_results(self):
        image = ROOT / "build/private.iso"
        report = {"ok": True, "booted": True, "markers_checked": True, "exit_code": 0,
                  "missing_markers": [], "forbidden_hits": [], "iso": str(image)}
        verify_result(report, BOOT_CASES[0], image)
        for key, value in (("markers_checked", False), ("ok", False), ("booted", False),
                           ("exit_code", 1), ("missing_markers", ["expected"]),
                           ("forbidden_hits", ["fault"]), ("iso", str(image.with_suffix(".other")))):
            with self.subTest(key=key):
                with self.assertRaises(RuntimeError):
                    verify_result({**report, key: value}, BOOT_CASES[0], image)

    def test_arm_archive_count_must_be_exact_not_marker_prefix(self):
        image = ROOT / "build/private.iso"
        report = {"ok": True, "booted": True, "markers_checked": True, "exit_code": 0,
                  "missing_markers": [], "forbidden_hits": [], "iso": str(image),
                  "boot_serial": "[Green Tea] DUNITRD1 archive validated; files=7\n"
                                 "[Green Tea] AArch64 archive ELF map/copy/permissions/destroy: images=5\n"}
        case = BOOT_CASES[2]
        verify_result(report, case, image)
        with self.assertRaises(RuntimeError):
            verify_result({**report, "boot_serial": report["boot_serial"].replace("files=7", "files=70")}, case, image)
        with self.assertRaises(RuntimeError):
            verify_result({**report, "boot_serial": report["boot_serial"].replace("images=5", "images=50")}, case, image)

    def test_pinned_input_rejects_replaced_or_missing_binary(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            image = directory / "BOOTAA64.EFI"
            image.write_bytes(b"fixture")
            expected = {image.name: hashlib.sha256(b"fixture").hexdigest()}
            verify_limine_files(directory, expected)
            image.write_bytes(b"changed")
            with self.assertRaises(ValueError):
                verify_limine_files(directory, expected)
            image.unlink()
            with self.assertRaises(ValueError):
                verify_limine_files(directory, expected)


if __name__ == "__main__":
    unittest.main()
