#!/usr/bin/env python3
"""Exercise the actual bounded ARM firmware CPU/PSCI topology decoder."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from dunit_cli import ROOT


class ArmSmpTopology(unittest.TestCase):
    def test_exact_fdt_topology_and_power_transition(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            (folder / "src").mkdir()
            (folder / "Cargo.toml").write_text(
                '[package]\nname="arm_smp_dt_test"\nversion="0.0.0"\nedition="2021"\n'
                '[dependencies]\nfdt="=0.1.5"\n[features]\narm-secondary-probe=[]\n')
            source = ROOT / "hal/arch/aarch64/smp_dt.rs"
            (folder / "src/lib.rs").write_text(f'#![allow(dead_code)]\n#[path = r#"{source}"#]\nmod smp_dt;\n')
            subprocess.run([os.environ.get("CARGO", "cargo"), "test", "--offline",
                            "--manifest-path", str(folder / "Cargo.toml"), "--features", "arm-secondary-probe",
                            "--target-dir", str(folder / "target")],
                           cwd=folder, check=True, timeout=60)


if __name__ == "__main__":
    unittest.main()
