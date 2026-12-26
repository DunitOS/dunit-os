#!/usr/bin/env python3
"""Exercise the previous-release ELF inventory, including ISO extraction."""

import hashlib
import json
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest

from check_image_profile import LIBC_SO, MUSL_INTERPRETER
from check_release_dynamic_elf import inventory
from check_userspace_elf import check, InvalidElf
from test_previous_release_static import LUA_SOURCE, release_lua


CLI = Path(__file__).with_name("check_release_dynamic_elf.py").resolve()


def build_elf(interpreter=None, *, kind=3, machine=62):
    # Sectionless, structurally valid synthetic ELF. It is never executed.
    data = bytearray(512)
    data[:7] = b"\x7fELF\x02\x01\x01"
    base = 0x400000 if kind == 2 else 0
    entry = base + 480
    segments = [(1, 5, 0, base, base, len(data), len(data), 4096),
                (0x6474e551, 6, 0, 0, 0, 0, 0, 16)]
    if interpreter is not None:
        raw = interpreter.encode() + b"\0"
        data[352:352 + len(raw)] = raw
        segments += [(3, 4, 352, base + 352, base + 352, len(raw), len(raw), 1),
                     (2, 4, 416, base + 416, base + 416, 16, 16, 8)]
    struct.pack_into("<HHIQQQIHHHHHH", data, 16, kind, machine, 1, entry, 64, 0, 0,
                     64, 56, len(segments), 0, 0, 0)
    for i, segment in enumerate(segments):
        struct.pack_into("<IIQQQQQQ", data, 64 + i * 56, *segment)
    return bytes(data)


def build_archive(entries):
    def file_entry(path, payload):
        name = path.encode()
        return struct.pack("<II", len(name), len(payload)) + name + payload

    return b"DUNITRD1" + struct.pack("<I", len(entries)) + b"".join(
        file_entry(path, payload) for path, payload in entries.items()
    )


class ArchitectureProfileTests(unittest.TestCase):
    def test_static_profiles_require_the_selected_machine(self):
        x86 = build_elf(kind=2, machine=62)
        arm = build_elf(kind=2, machine=183)
        # Keep the existing default behavior and allow only explicit ARM.
        self.assertEqual(check(x86), check(x86, architecture="x86_64"))
        self.assertEqual(check(arm, architecture="aarch64")["loads"], 1)
        with self.assertRaisesRegex(InvalidElf, "expected x86_64"):
            check(arm)
        with self.assertRaisesRegex(InvalidElf, "expected aarch64"):
            check(x86, architecture="aarch64")
        with self.assertRaisesRegex(InvalidElf, "unsupported userspace architecture"):
            check(arm, architecture="riscv64")

    def test_arm_profile_keeps_static_security_checks(self):
        with self.assertRaisesRegex(InvalidElf, "expected static ET_EXEC"):
            check(build_elf(kind=3, machine=183), architecture="aarch64")
        with self.assertRaisesRegex(InvalidElf, "dynamic userspace profile"):
            check(build_elf(kind=3, machine=183), allow_dynamic=True, architecture="aarch64")
        for field in ("writable executable LOAD", "executable GNU_STACK", "expected aarch64"):
            bad = bytearray(build_elf(kind=2, machine=183))
            if field == "writable executable LOAD":
                struct.pack_into("<I", bad, 68, 7)
            elif field == "executable GNU_STACK":
                struct.pack_into("<I", bad, 64 + 56 + 4, 7)
            else:
                struct.pack_into("<I", bad, 48, 1) # nonzero e_flags
            with self.assertRaisesRegex(InvalidElf, field):
                check(bad, architecture="aarch64")

    def test_arm_entry_and_load_match_instruction_and_page_profile(self):
        for field in ("entry is not instruction-aligned", "LOAD does not match the 4 KiB"):
            bad = bytearray(build_elf(kind=2, machine=183))
            if field.startswith("entry"):
                struct.pack_into("<Q", bad, 24, 0x400001)
            else:
                struct.pack_into("<Q", bad, 64 + 48, 65536)
            with self.assertRaisesRegex(InvalidElf, field):
                check(bad, architecture="aarch64")

class InventoryTests(unittest.TestCase):
    def test_native_static_foreign_and_nonelf_are_distinguished(self):
        foreign = "/lib64/ld-linux-x86-64.so.2"
        native_exec = build_elf(MUSL_INTERPRETER, kind=2)
        report = inventory({"/pie": build_elf(MUSL_INTERPRETER), "/exec": native_exec,
                            "/static": build_elf(kind=2), "/foreign": build_elf(foreign),
                            "/other": build_elf(machine=183), "/note": b"not an ELF",
                            LIBC_SO: build_elf()})
        self.assertEqual(report["elf_entries"], 6)
        self.assertEqual(report["archive_entries"], 7)
        self.assertEqual([(x["path"], x["type"]) for x in report["native_pt_interp"]],
                         [("/exec", "ET_EXEC"), ("/pie", "ET_DYN")])
        self.assertEqual(report["native_pt_interp"][0]["sha256"], hashlib.sha256(native_exec).hexdigest())
        self.assertEqual(report["foreign_pt_interp"][0]["interpreter"], foreign)
        self.assertEqual(report["other_elf_paths"], ["/other"])
        self.assertEqual(report["native_runtime_files"], {LIBC_SO: True, MUSL_INTERPRETER: False})

    def test_runtime_files_without_interpreter_are_not_consumers(self):
        runtime = build_elf()
        report = inventory({LIBC_SO: runtime, MUSL_INTERPRETER: runtime})
        self.assertEqual(report["native_pt_interp"], [])
        self.assertEqual(report["foreign_pt_interp"], [])
        self.assertEqual(report["native_runtime_files"], {LIBC_SO: True, MUSL_INTERPRETER: True})

    def test_malformed_header_is_not_a_negative_result(self):
        with self.assertRaisesRegex(ValueError, "/short: truncated ELF identification"):
            inventory({"/short": b"\x7fELF"})
        with self.assertRaisesRegex(ValueError, "/short: invalid program-header table"):
            inventory({"/short": build_elf(MUSL_INTERPRETER)[:150]})

    def test_malformed_interpreter_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "invalid or duplicate PT_INTERP"):
            inventory({"/root-path": build_elf("/")})
        missing_nul = bytearray(build_elf(MUSL_INTERPRETER))
        missing_nul[352 + len(MUSL_INTERPRETER)] = ord("x")
        with self.assertRaisesRegex(ValueError, "NUL-terminated absolute path"):
            inventory({"/broken": missing_nul})
        duplicate = bytearray(build_elf(MUSL_INTERPRETER))
        duplicate[232:288] = duplicate[176:232]
        with self.assertRaisesRegex(ValueError, "duplicate PT_INTERP"):
            inventory({"/dup": duplicate})

    def test_native_candidate_must_meet_elf_profile(self):
        malformed = bytearray(build_elf(MUSL_INTERPRETER))
        struct.pack_into("<I", malformed, 68, 7)  # Make the executable LOAD writable.
        with self.assertRaisesRegex(ValueError, "writable executable LOAD"):
            inventory({"/bad-native": malformed})


@unittest.skipUnless(shutil.which("xorriso"), "ISO integration tests require xorriso")
class IsoTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="release-elf-host-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def iso(self, archive, data):
        source = self.root / "tree"
        archive_file = source / archive.lstrip("/")
        archive_file.parent.mkdir(parents=True, exist_ok=True)
        archive_file.write_bytes(data)
        image = self.root / "sample.iso"
        subprocess.run(["xorriso", "-as", "mkisofs", "-R", "-o", str(image), str(source)],
                       check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        return image, hashlib.sha256(image.read_bytes()).hexdigest()

    def invoke(self, image, digest, *options):
        return subprocess.run([sys.executable, str(CLI), str(image), "--sha256", digest, *options],
                              capture_output=True, text=True, check=False)

    def test_native_candidate_from_current_archive_path(self):
        archive = build_archive({"/native": build_elf(MUSL_INTERPRETER)})
        image, digest = self.iso("/boot/root-archive.bin", archive)
        result = self.invoke(image, digest.upper(), "--require-native")
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["iso_sha256"], digest)
        self.assertEqual(report["archive_sha256"], hashlib.sha256(archive).hexdigest())
        self.assertEqual(report["native_pt_interp"][0]["path"], "/native")

    def test_legacy_archive_and_absence_exit_status(self):
        static = build_elf(kind=2)
        image, digest = self.iso("/boot/initrd.img", build_archive({LUA_SOURCE: static}))
        absent = self.invoke(image, digest, "--archive", "/boot/initrd.img", "--require-native")
        self.assertEqual(absent.returncode, 1, absent.stderr)
        self.assertEqual(json.loads(absent.stdout)["native_pt_interp"], [])
        self.assertEqual(release_lua(image, digest, "/boot/initrd.img"), static)
        missing = self.invoke(image, digest)
        self.assertEqual(missing.returncode, 2, missing.stderr)
        self.assertIn("could not extract", missing.stderr)

    def test_malformed_image_is_not_an_empty_inventory(self):
        image, digest = self.iso("/boot/root-archive.bin", b"not a Dunit archive")
        bad_archive = self.invoke(image, digest)
        self.assertEqual(bad_archive.returncode, 2, bad_archive.stderr)
        self.assertIn("invalid initrd header", bad_archive.stderr)
        bad_hash = self.invoke(image, "0" * 64)
        self.assertEqual(bad_hash.returncode, 2, bad_hash.stderr)
        self.assertIn("release ISO SHA-256 mismatch", bad_hash.stderr)


if __name__ == "__main__":
    unittest.main()
