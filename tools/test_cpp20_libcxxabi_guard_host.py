#!/usr/bin/env python3
"""Deterministic source/provenance controls; no LLVM build or guest."""

import hashlib
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk/runtime"))
import build_libcxxabi as static
import build_libcxxabi_shared as shared


def digest(content):
    return hashlib.sha256(content).hexdigest()


class GuardTransform(unittest.TestCase):
    def test_only_the_pristine_exact_branch_changes(self):
        before = b"// prefix\n" + static.GUARD_UPSTREAM + b"// original wait/release/abort\n"
        after = b"// prefix\n" + static.GUARD_DUNIT + b"// original wait/release/abort\n"
        with patch.multiple(static, GUARD_SOURCE_SHA256=digest(before), GUARD_ADAPTED_SHA256=digest(after)):
            actual = static.adapt_guard_header(before)
            self.assertEqual(actual, after)
            self.assertIn(b"const pid_t tid = ::gettid();\n  if (tid <= 0)\n    ABORT_WITH_MESSAGE", actual)
            self.assertNotIn(b"syscall(SYS_gettid)", actual)
            with self.assertRaisesRegex(ValueError, "unexpected pinned"):
                static.adapt_guard_header(before + b"drift")
            with self.assertRaisesRegex(ValueError, "unexpected pinned"):
                static.adapt_guard_header(actual)
        with patch.multiple(static, GUARD_SOURCE_SHA256=digest(before), GUARD_ADAPTED_SHA256="0" * 64):
            with self.assertRaisesRegex(ValueError, "adapted.*identity"):
                static.adapt_guard_header(before)

    def test_missing_or_duplicate_branch_rejected_even_with_digest_match(self):
        for original in (b"missing", static.GUARD_UPSTREAM * 2):
            with self.subTest(original=original), patch.object(static, "GUARD_SOURCE_SHA256", digest(original)):
                with self.assertRaisesRegex(ValueError, "unexpected pinned"):
                    static.adapt_guard_header(original)


class GuardProviders(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.sysroot = Path(work.name).resolve() / "sysroot"
        (self.sysroot / "lib").mkdir(parents=True)
        self.libc = self.sysroot / "lib/libc.a"
        self.libc.write_bytes(b"exact archive")
        self.archive_sha = digest(b"exact archive")
        config = patch.object(static, "GUARD_LIBC_ARCHIVE_SHA256", self.archive_sha)
        config.start()
        self.addCleanup(config.stop)

    def test_exact_static_only_archive_needs_no_shared_libc_or_loader(self):
        self.assertFalse((self.sysroot / "lib/libc.so").exists())
        self.assertFalse((self.sysroot / "lib/ld-musl-x86_64.so.1").exists())
        with patch.object(static, "strong_archive_function", return_value=True) as strong:
            receipt = static.native_guard_receipt(self.sysroot, "nm", {})
            self.assertEqual(receipt, {"strategy": "dunit-musl-tcb-gettid-v1", "provider": "gettid",
                                       "upstream_guard_sha256": static.GUARD_SOURCE_SHA256,
                                       "adapted_guard_sha256": static.GUARD_ADAPTED_SHA256,
                                       "libc_archive_sha256": self.archive_sha})
            strong.assert_called_once_with("nm", self.libc, "gettid", {})
        with patch.object(static, "strong_archive_function", return_value=False):
            with self.assertRaisesRegex(ValueError, "strong libc.a gettid"):
                static.native_guard_receipt(self.sysroot, "nm", {})

    def test_exact_static_candidate_cannot_be_used_as_shared_parent(self):
        for candidate_name in ("GUARD_STATIC_CANDIDATE_LIBC_SHA256", "GUARD_STRICT_STACK_STATIC_LIBC_SHA256"):
            with self.subTest(candidate_name=candidate_name):
                candidate = b"exact static-only candidate"
                self.libc.write_bytes(candidate)
                candidate_sha = digest(candidate)
                with patch.object(static, candidate_name, candidate_sha), \
                     patch.object(static, "strong_archive_function", return_value=True) as strong:
                    static_receipt = static.native_guard_receipt(self.sysroot, "nm", {})
                    self.assertEqual(static_receipt["libc_archive_sha256"], candidate_sha)
                    self.assertIsNone(static.native_guard_receipt(self.sysroot, "nm", {}, allow_static_candidate=False))
                    self.assertEqual(strong.call_count, 1)
                    # Both a new unqualified dynamic pair and a mixed historical
                    # dynamic pair must reject this candidate static receipt.
                    args = (self.sysroot, Path("/llvm"), Path("abi.a"))
                    for pair in ({key: "0" * 64 for key in shared.GUARD_SHARED_LIBC}, shared.GUARD_SHARED_LIBC):
                        with self.assertRaisesRegex(ValueError, "unverified static parent"):
                            shared.verify_guard_parent(*args, {static.GUARD_IDENTITY: static_receipt}, pair, "", {})
                with patch.object(static, candidate_name, candidate_sha), \
                     patch.object(static, "strong_archive_function", return_value=False):
                    with self.assertRaisesRegex(ValueError, "strong libc.a gettid"):
                        static.native_guard_receipt(self.sysroot, "nm", {})
                # Unrelated bytes still cannot select any adaptation.
                self.libc.write_bytes(candidate + b"drift")
                with patch.object(static, candidate_name, candidate_sha), \
                     patch.object(static, "strong_archive_function") as strong:
                    self.assertIsNone(static.native_guard_receipt(self.sysroot, "nm", {}))
                    strong.assert_not_called()


    def test_legacy_not_adapted_and_outside_provider_rejected(self):
        self.libc.write_bytes(b"different legacy bytes")
        with patch.object(static, "strong_archive_function") as strong:
            self.assertIsNone(static.native_guard_receipt(self.sysroot, "nm", {}))
            strong.assert_not_called()
        arbitrary = self.sysroot.parent / "outside"
        arbitrary.write_bytes(b"exact archive")
        self.libc.unlink()
        self.libc.symlink_to(arbitrary)
        with self.assertRaisesRegex(ValueError, "escapes the sysroot"):
            static.native_guard_receipt(self.sysroot, "nm", {})

    def test_static_guard_object_keeps_real_guard_and_never_uses_raw_syscall(self):
        tools = {"llvm-ar": "ar", "llvm-nm": "nm"}
        good = (b"gettid U 0 0\n__cxa_guard_acquire T 0 1\n"
                b"__cxa_guard_release T 0 1\n__cxa_guard_abort T 0 1\n")
        with patch.object(static.subprocess, "check_output",
                          side_effect=["cxa_guard.cpp.o\n", b"pinned member bytes", good]) as command:
            static.verify_guard_archive(tools, "abi.a", {})
            self.assertEqual(command.call_args.args[0], ["nm", "--extern-only", "--format=posix", "-"])
            self.assertEqual(command.call_args.kwargs["input"], b"pinned member bytes")
        for output in (good + b"syscall U 0 0\n", good.replace(b"gettid U", b"gettid w"),
                       good + b"gettid U 0 0\n", good.replace(b"__cxa_guard_abort T", b"__cxa_guard_abort w")):
            with self.subTest(output=output), patch.object(static.subprocess, "check_output",
                    side_effect=["cxa_guard.cpp.o\n", b"pinned member bytes", output]):
                with self.assertRaisesRegex(ValueError, "unexpected native symbol"):
                    static.verify_guard_archive(tools, "abi.a", {})
        with patch.object(static.subprocess, "check_output", return_value="cxa_guard.cpp.o\ncxa_guard.cpp.o\n"):
            with self.assertRaisesRegex(ValueError, "one pinned"):
                static.verify_guard_archive(tools, "abi.a", {})

    def test_shared_requires_exact_static_receipt_and_actual_strong_libc(self):
        provider = "  1: 0000000000044e2e 13 FUNC GLOBAL DEFAULT 9 gettid\n"
        args = (self.sysroot, Path("/llvm"), Path("abi.a"))
        receipt = {"strategy": "dunit-musl-tcb-gettid-v1", "provider": "gettid",
                   "libc_archive_sha256": self.archive_sha}
        both = shared.GUARD_SHARED_LIBC.copy()
        with patch.object(shared, "native_guard_receipt", return_value=receipt), \
             patch.object(shared, "verify_guard_archive") as archive:
            for stale in ({}, {static.GUARD_IDENTITY: {"provider": "gettid"}}):
                with self.subTest(stale=stale), self.assertRaisesRegex(ValueError, "does not match"):
                    shared.verify_guard_parent(*args, stale, both, provider, {})
            for name in both:
                with self.subTest(name=name), self.assertRaisesRegex(ValueError, "exact shared libc/loader"):
                    shared.verify_guard_parent(*args, {static.GUARD_IDENTITY: receipt},
                                               {**both, name: "0" * 64}, provider, {})
            with self.assertRaises(ValueError):
                shared.verify_guard_parent(*args, {static.GUARD_IDENTITY: receipt}, both,
                                           provider.replace("GLOBAL", "WEAK"), {})
            archive.assert_not_called()
            self.assertEqual(shared.verify_guard_parent(*args, {static.GUARD_IDENTITY: receipt}, both, provider, {}),
                             {**receipt, "shared_libc_inputs": both})
            archive.assert_called_once()
        with patch.object(shared, "native_guard_receipt", return_value=None):
            legacy = {key: "0" * 64 for key in both}
            self.assertIsNone(shared.verify_guard_parent(*args, {}, legacy, "", {}))
            with self.assertRaisesRegex(ValueError, "unverified static parent"):
                shared.verify_guard_parent(*args, {static.GUARD_IDENTITY: None}, legacy, "", {})
            with self.assertRaisesRegex(ValueError, "exact adapted static parent"):
                shared.verify_guard_parent(*args, {}, both, provider, {})


if __name__ == "__main__":
    unittest.main()
