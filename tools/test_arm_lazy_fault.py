#!/usr/bin/env python3
"""Exercise the actual narrow ARM64 lower-EL demand-fault classifier."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from dunit_cli import ROOT


class ArmLazyFault(unittest.TestCase):
    def test_only_lower_data_translation_faults(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            wrapper = folder / "wrapper.rs"
            source = ROOT / "hal/arch/aarch64/lazy_fault.rs"
            # Use Rust's raw string so paths are passed literally.
            wrapper.write_text(f'#[path = r#"{source}"#]\nmod lazy_fault;\n')
            binary = folder / "lazy_fault"
            subprocess.run([os.environ.get("RUSTC", "rustc"), "--edition=2021",
                            "--test", str(wrapper), "-o", str(binary)], check=True)
            subprocess.run([str(binary)], check=True, timeout=30)


if __name__ == "__main__":
    unittest.main()
