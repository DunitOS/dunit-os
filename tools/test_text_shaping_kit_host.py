#!/usr/bin/env python3
"""Independent text-kit packaging tests without registry or network access."""

import hashlib
import io
import json
from pathlib import Path
import sys
import tarfile
import tomllib
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk"))
import stage_text_shaping_smoke as stage
import text_shaping_kit as kit


class TextShapingKitTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def test_exact_lock_contains_only_approved_sources(self):
        names = {p["name"]: p["version"] for p in kit.locked_packages(kit.SOURCE)}
        self.assertEqual(len(names), 13)
        self.assertEqual(names["unicode-bidi"], "0.3.18")
        self.assertEqual(names["rustybuzz"], "0.20.1")
        self.assertEqual(names["unicode-properties"], "0.1.3")
        self.assertEqual(names["unicode-script"], "0.5.7")
        (self.root / "Cargo.lock").write_text("different lock")
        with self.assertRaisesRegex(ValueError, "reviewed closure"):
            kit.locked_packages(self.root)

    def test_base_sdk_manifest_is_not_a_kit_manifest(self):
        (self.root / kit.bundle.MANIFEST).write_text(json.dumps({"schema_version": 1, "files": {}}))
        with self.assertRaisesRegex(ValueError, "not the independent"):
            kit.verify(self.root)

    def test_wrong_digest_link_and_traversal_never_install(self):
        cases = (("../../outside", tarfile.REGTYPE), ("link", tarfile.SYMTYPE))
        archive, output = self.root / "archive.tar.gz", self.root / "not-installed"
        for name, kind in cases:
            with self.subTest(name=name):
                with tarfile.open(archive, "w:gz") as tar:
                    member = tarfile.TarInfo(name)
                    member.type = kind
                    member.mode = 0o644
                    if kind == tarfile.REGTYPE:
                        member.size = 1
                        tar.addfile(member, io.BytesIO(b"x"))
                    else:
                        member.linkname = "/outside"
                        tar.addfile(member)
                with self.assertRaisesRegex(ValueError, "expected SHA-256"):
                    kit.install(archive, output, "0" * 64)
                actual = hashlib.sha256(archive.read_bytes()).hexdigest()
                with self.assertRaises(ValueError):
                    kit.install(archive, output, actual)
                self.assertFalse(output.exists())

    def test_verify_rejects_integrity_mismatch_before_vendor_read(self):
        file = self.root / "payload"
        file.write_text("before")
        seal = {"kind": kit.KIND, "schema_version": 1,
                "files": {"payload": {"sha256": kit.bundle.digest(file), "size": file.stat().st_size,
                                      "mode": file.stat().st_mode & 0o777}}}
        (self.root / kit.bundle.MANIFEST).write_text(json.dumps(seal))
        file.write_text("after")
        with self.assertRaisesRegex(ValueError, "file integrity mismatch"):
            kit.verify(self.root)


    def test_native_lock_checks_actual_transitive_version_and_checksum(self):
        # Put a new version into the base SDK's side of the merged graph. The
        # exact stage resolve is still valid as long as the shaping kit does
        # not refer to that version.
        lock = self.root / "Cargo.lock"
        source = (kit.SOURCE / "Cargo.lock").read_text()
        extra = ('\n[[package]]\nname = "log"\nversion = "0.4.36"\n'
                 f'source = "{kit.ORIGIN}"\nchecksum = "{"0" * 64}"\n')
        selected = source.replace(' "log",', ' "log 0.4.35",') + extra
        original = next(p for p in tomllib.loads(source)["package"] if p["name"] == "log")
        with patch.object(kit, "verify") as verify_kit:
            lock.write_text(selected)
            self.assertEqual(stage.verify_project_lock(kit.SOURCE, self.root), 13)
            verify_kit.assert_called_once_with(kit.SOURCE)

            lock.write_text(selected.replace(' "log 0.4.35",', ' "log 0.4.36",'))
            with self.assertRaisesRegex(ValueError, "unreviewed kit lock dependency: log 0.4.36"):
                stage.verify_project_lock(kit.SOURCE, self.root)

            lock.write_text(selected.replace(original["checksum"], "f" * 64))
            with self.assertRaisesRegex(ValueError, "unreviewed kit lock dependency: log 0.4.35"):
                stage.verify_project_lock(kit.SOURCE, self.root)

            lock.write_text(selected.replace(' "log 0.4.35",', ' "log",'))
            with self.assertRaisesRegex(ValueError, "ambiguous kit lock dependency: log"):
                stage.verify_project_lock(kit.SOURCE, self.root)


    def test_build_std_vendor_must_match_sealed_rust_src_lock_and_files(self):
        sdk, rust = self.root / "sdk", self.root / "rust"
        package = rust / "vendor/std-probe-1.0.0"
        package.mkdir(parents=True)
        sdk.mkdir()
        checksum = "a" * 64
        lock = rust / "Cargo.lock"
        lock.write_text(f'version = 4\n\n[[package]]\nname = "std-probe"\nversion = "1.0.0"\n'
                        f'source = "{kit.ORIGIN}"\nchecksum = "{checksum}"\n')
        layout = sdk / "sdk-layout.json"
        layout.write_text(json.dumps({"rust_source_lock_sha256": "0" * 64}))
        with self.assertRaisesRegex(ValueError, "rust-src lock does not match"):
            stage.add_rust_source_vendor(sdk, rust, {})
        layout.write_text(json.dumps({"rust_source_lock_sha256": kit.bundle.digest(lock)}))
        crate = package / "file"
        crate.write_text("before")
        receipt = {"package": checksum, "files": {"file": kit.bundle.digest(crate)}}
        (package / ".cargo-checksum.json").write_text(json.dumps(receipt))
        staged = {}
        stage.add_rust_source_vendor(sdk, rust, staged)
        self.assertEqual(staged, {"std-probe-1.0.0": package})
        crate.write_text("after")
        with self.assertRaisesRegex(ValueError, "vendored files differ"):
            stage.add_rust_source_vendor(sdk, rust, {})


if __name__ == "__main__":
    unittest.main()
