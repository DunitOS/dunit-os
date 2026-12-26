#!/usr/bin/env python3
"""Exercise the actual common user-span and leaf-permission helpers."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

from dunit_cli import ROOT


class UserVm(unittest.TestCase):
    def test_exact_bounds_page_spans_and_permissions(self):
        with tempfile.TemporaryDirectory() as folder:
            binary = Path(folder) / "user_vm"
            subprocess.run(
                [os.environ.get("RUSTC", "rustc"), "--edition=2021", "--test",
                 str(ROOT / "kernel/src/memory/user_vm.rs"), "-o", str(binary)],
                check=True,
            )
            subprocess.run([str(binary)], check=True, timeout=30)


if __name__ == "__main__":
    unittest.main()
