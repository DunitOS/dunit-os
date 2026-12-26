#!/usr/bin/env python3
"""Portable preview validation against an actual dual build (no synthetic ELF acceptance)."""
import argparse
import json
from pathlib import Path
import shutil
import tempfile
import unittest

import dunit_portable as portable
from check_userspace_elf import check

ROOT = Path(__file__).resolve().parents[1]
GENERATION = None


class Preview(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.package = self.root / "package"
        shutil.copytree(GENERATION / "package", self.package)
        self.app, self.manifest, self.variants, self.resources = portable.verify(self.package)

    def alter(self, edit):
        path = self.package / "artifacts.json"
        index = json.loads(path.read_text())
        edit(index)
        path.write_text(json.dumps(index))

    def test_one_manifest_and_native_selection(self):
        index = json.loads((self.package / "artifacts.json").read_text())
        self.assertEqual(len(index["resources"]), 2)
        self.assertEqual(len({r["blob"] for r in index["resources"]}), 1)
        self.assertEqual(len(list((self.package / "resources").iterdir())), 1)
        for arch in portable.TARGETS:
            out = portable.select(self.package, arch, self.root / arch)
            self.assertEqual((out / "app" / self.app.binary).read_bytes(), self.variants[arch])
            self.assertEqual(list((out / "app").iterdir()), [out / "app" / self.app.binary])
            self.assertEqual((out / "system/share/dunit/apps" / self.app.id / "dunit.toml").read_bytes(), self.manifest)
            for path, data in self.resources.items(): self.assertEqual((out / path).read_bytes(), data)
            self.assertEqual(check(self.variants[arch], architecture=arch)["symbols"], 0)
            original = (GENERATION / "symbols" / arch / (self.app.binary + ".elf")).read_bytes()
            self.assertEqual(portable.digest(original), index["targets"][arch]["symbol_elf_sha256"])
            self.assertGreater(check(original, architecture=arch)["symbols"], 0)
            self.assertEqual(portable.loaded_identity(original), portable.loaded_identity(self.variants[arch]))
            self.assertEqual(portable.compress(self.variants[arch]), (self.package / index["targets"][arch]["path"]).read_bytes())

    def test_missing_isa_fails_even_selecting_other(self):
        self.alter(lambda index: index["targets"].pop("aarch64"))
        out = self.root / "never"
        with self.assertRaisesRegex(ValueError, "both native"): portable.select(self.package, "x86_64", out)
        self.assertFalse(out.exists())

    def test_missing_target_payload_fails(self):
        (self.package / "payload/aarch64" / (self.app.binary + ".elf.gz")).unlink()
        with self.assertRaises(ValueError): portable.verify(self.package)

    def test_fully_rehashed_wrong_machine_still_rejected(self):
        raw = self.variants["x86_64"]
        encoded = portable.compress(raw)
        path = self.package / "payload/aarch64" / (self.app.binary + ".elf.gz")
        path.write_bytes(encoded)
        def edit(index):
            item = index["targets"]["aarch64"]
            item.update(elf_bytes=len(raw), elf_sha256=portable.digest(raw), gzip_bytes=len(encoded), gzip_sha256=portable.digest(encoded))
        self.alter(edit)
        with self.assertRaisesRegex(ValueError, "aarch64 native ELF"): portable.verify(self.package)

    def test_non_integer_machine_and_manifest_size_and_unstripped_rejected(self):
        path = self.package / "artifacts.json"
        base = path.read_bytes()
        self.alter(lambda index: index["targets"]["aarch64"].update(machine=183.0))
        with self.assertRaisesRegex(ValueError, "target identity"): portable.verify(self.package)
        path.write_bytes(base)
        self.alter(lambda index: index.update(manifest_bytes=float(index["manifest_bytes"])))
        with self.assertRaisesRegex(ValueError, "manifest integrity"): portable.verify(self.package)
        path.write_bytes(base)
        raw = (GENERATION / "symbols/x86_64" / (self.app.binary + ".elf")).read_bytes()
        encoded = portable.compress(raw)
        (self.package / "payload/x86_64" / (self.app.binary + ".elf.gz")).write_bytes(encoded)
        def edit(index):
            index["targets"]["x86_64"].update(elf_bytes=len(raw), elf_sha256=portable.digest(raw), gzip_bytes=len(encoded), gzip_sha256=portable.digest(encoded))
        self.alter(edit)
        with self.assertRaisesRegex(ValueError, "symbol table"): portable.verify(self.package)

    def test_hash_mismatch_and_unlisted_file(self):
        path = self.package / "payload/x86_64" / (self.app.binary + ".elf.gz")
        before = path.read_bytes(); path.write_bytes(before + b"bad")
        with self.assertRaisesRegex(ValueError,"integrity"): portable.verify(self.package)
        path.write_bytes(before); (self.package / "bad").write_bytes(b"not listed")
        with self.assertRaisesRegex(ValueError,"unexpected"): portable.verify(self.package)

    def test_resource_scope_duplicate_symlink_and_corruption(self):
        original = (self.package / "artifacts.json").read_bytes()
        self.alter(lambda index: index["resources"][0].update(path="system/boot-services/evil"))
        with self.assertRaisesRegex(ValueError,"namespace"): portable.verify(self.package)
        (self.package / "artifacts.json").write_bytes(original)
        self.alter(lambda index: index["resources"].append(index["resources"][0]))
        with self.assertRaisesRegex(ValueError,"duplicate"): portable.verify(self.package)
        (self.package / "artifacts.json").write_bytes(original)
        path = next((self.package / "resources").iterdir()); before = path.read_bytes(); path.write_bytes(b"different")
        with self.assertRaisesRegex(ValueError,"integrity"): portable.verify(self.package)
        path.unlink(); outside = self.root / "outside"; outside.write_bytes(before); path.symlink_to(outside)
        with self.assertRaisesRegex(ValueError,"symlink"): portable.verify(self.package)

    def test_abi_mismatch_and_duplicate_json_key(self):
        path = self.package / "artifacts.json"; original=path.read_text()
        self.alter(lambda index: index.update(abi_sha256="0"*64))
        with self.assertRaisesRegex(ValueError,"ABI"): portable.verify(self.package)
        path.write_text(original.rsplit("}",1)[0]+',"id":"bad"}')
        with self.assertRaisesRegex(ValueError,"duplicate JSON key"): portable.verify(self.package)

    def test_second_target_failure_no_new_generation_or_overwrite(self):
        lock = self.root / "Cargo.lock";lock.write_bytes(b"test input lock")
        destination = self.root / "new"
        original = GENERATION / "symbols/x86_64" / (self.app.binary + ".elf")
        targets = []
        def compile_target(arch):
            targets.append(arch)
            if arch == "aarch64": raise RuntimeError("actual second-stage compiler refusal fixture")
            return original
        with self.assertRaisesRegex(RuntimeError,"second-stage compiler refusal"):
            portable.build_preview(destination,self.app,None,compile_target,lock,ROOT)
        self.assertEqual(targets,["x86_64","aarch64"])
        self.assertFalse(destination.exists())
        destination.mkdir(); (destination / "untouched").write_bytes(b"previous")
        targets.clear()
        with self.assertRaisesRegex(ValueError,"already exists"):
            portable.build_preview(destination,self.app,None,compile_target,lock,ROOT)
        self.assertEqual(targets,[])
        self.assertEqual((destination / "untouched").read_bytes(),b"previous")


    def test_content_addressed_exact_reuse_and_corrupt_generation(self):
        target = self.root / "profile"
        def make(stage):
            shutil.copytree(GENERATION / "package", stage / "package")
            shutil.copytree(GENERATION / "symbols", stage / "symbols")
        result = portable.publish_cached_generation(target, make)
        self.assertEqual(result.name, portable.digest((result / "package/artifacts.json").read_bytes()))
        self.assertEqual(portable.publish_cached_generation(target, make), result)
        self.assertEqual([f for f in target.iterdir() if f.is_dir()], [result])
        symbol = result / "symbols/x86_64" / (self.app.binary + ".elf")
        original = symbol.read_bytes(); symbol.write_bytes(original + b"tamper")
        with self.assertRaisesRegex(ValueError, "generation bytes differ"):
            portable.publish_cached_generation(target, make)
        self.assertEqual(symbol.read_bytes(), original + b"tamper")
        self.assertEqual([f for f in target.iterdir() if f.is_dir()], [result])
        symbol.write_bytes(original)
        with self.assertRaisesRegex(RuntimeError, "second-stage"):
            portable.publish_cached_generation(target, lambda stage: (_ for _ in ()).throw(RuntimeError("second-stage")))
        self.assertEqual(portable.publish_cached_generation(target, make), result)


if __name__ == "__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--generation", required=True, type=Path)
    opts=parser.parse_args();GENERATION=opts.generation.resolve()
    unittest.main(argv=[__file__],verbosity=2)
