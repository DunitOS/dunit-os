#!/usr/bin/env python3
"""The projection reads only bounded, pinned metadata from a local Git object database."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

from pbc_search_snapshot import build

RECIPE = b'''format=1
name="demo"
version="1.0"
description="Demo recipe"
commands=["democ"]
keywords=["test"]
[build]
targets=["x86_64"]
[source]
kind="archive"
sha256="0101010101010101010101010101010101010101010101010101010101010101"
'''


class SnapshotTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.git("init", "--quiet")

    def git(self, *args, data=b""):
        identity = {key: val for a in ("AUTHOR", "COMMITTER") for key, val in (
            (f"GIT_{a}_NAME", "Fixture"), (f"GIT_{a}_EMAIL", "fixture@localhost"))}
        return subprocess.check_output(["git", "-C", str(self.root), *args], input=data,
                                       env={**os.environ, **identity}).strip().decode()

    def commit(self, recipe=RECIPE, mode="100644"):
        blob = self.git("hash-object", "-w", "--stdin", data=recipe)
        # A tracked build script must never be executed or sourced by projection.
        script = self.git("hash-object", "-w", "--stdin", data=b"#!/bin/sh\ntouch WAS_EXECUTED\n")
        d = self.git("mktree", data=f"100755 blob {script}\tbuild.sh\n{mode} blob {blob}\tpackage.toml\n".encode())
        tree = self.git("mktree", data=f"040000 tree {d}\tdemo\n".encode())
        return self.git("commit-tree", tree, "-m", "input")

    def test_exact_commit_and_only_metadata(self):
        sha = self.commit()
        raw = build(self.root, sha)
        self.assertIn(f"DUNIT-PBC-SEARCH-V1\tdunit\t{sha}\t1\n".encode(), raw)
        self.assertIn(b"demo\t1.0\tx86_64\tdemoc\ttest\tDemo recipe\tarchive\t", raw)
        (self.root/"demo").mkdir()
        (self.root/"demo/package.toml").write_text("bad working tree")
        self.assertEqual(raw, build(self.root, sha))
        self.assertFalse((self.root/"WAS_EXECUTED").exists())

    def test_invalid_identity_symlink_and_metadata(self):
        with self.assertRaises(ValueError):
            build(self.root, "HEAD")
        for data, mode in ((RECIPE, "120000"), (RECIPE, "100755"),
                           (RECIPE.replace(b"x86_64", b"unknown"), "100644"),
                           (RECIPE.replace(b"01010101", b"xxxxxxxx"), "100644"),
                           (RECIPE.replace(b"Demo recipe", br"Demo\u001brecipe"), "100644"),
                           (RECIPE.replace(b'name="demo"', b'name="other"'), "100644")):
            with self.subTest(data=data, mode=mode), self.assertRaises(ValueError):
                build(self.root, self.commit(data, mode))


if __name__ == "__main__":
    unittest.main()
