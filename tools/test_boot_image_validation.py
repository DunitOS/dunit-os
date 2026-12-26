"""Structural fixture and mutation regressions (not executable EFI fixtures)."""
import struct
import unittest

from boot_image_validation import check_efi


def pe(machine: int) -> bytes:
    data = bytearray(1024)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 0x3c, 64)
    data[64:68] = b"PE\0\0"
    struct.pack_into("<HH", data, 68, machine, 1)
    struct.pack_into("<H", data, 84, 112)
    struct.pack_into("<H", data, 88, 0x20b)
    struct.pack_into("<I", data, 104, 0x1000)
    struct.pack_into("<II", data, 144, 0x2000, 512)
    struct.pack_into("<H", data, 156, 10)
    struct.pack_into("<IIII", data, 208, 256, 0x1000, 256, 512)
    struct.pack_into("<I", data, 236, 0x60000000)
    return bytes(data)


class BootImageValidation(unittest.TestCase):
    def test_native_machines_and_wrong_fallback(self):
        for arch, machine, other in (("x86_64", 0x8664, "aarch64"),
                                     ("aarch64", 0xaa64, "x86_64")):
            data = pe(machine)
            check_efi(data, arch)
            with self.assertRaisesRegex(ValueError, "wrong EFI machine"):
                check_efi(data, other)

    def test_reject_invalid_efi_subsystem_entry_extent_and_truncation(self):
        source = pe(0x8664)
        for offset, fmt, value in ((156, "<H", 3), (104, "<I", 0x1100),
                                   (220, "<I", 1020), (236, "<I", 0)):
            corrupt = bytearray(source)
            struct.pack_into(fmt, corrupt, offset, value)
            with self.assertRaises(ValueError):
                check_efi(corrupt, "x86_64")
        with self.assertRaises(ValueError):
            check_efi(source[:240], "x86_64")


if __name__ == "__main__":
    unittest.main()
