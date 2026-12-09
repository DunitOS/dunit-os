#!/usr/bin/env python3
"""Run host tests for ACPI I2C bindings, HID reports, and DesignWare transfers."""

import os
from pathlib import Path
import subprocess
import tempfile


def main():
    parser = Path(__file__).resolve().with_suffix(".rs")
    transport = parser.with_name("test_i2c_designware_host.rs")
    with tempfile.TemporaryDirectory() as directory:
        for source in (parser, transport):
            binary = Path(directory) / source.stem
            subprocess.run(
                [os.environ.get("RUSTC", "rustc"), "--edition=2021", "--test",
                 str(source), "-o", str(binary)],
                check=True,
            )
            subprocess.run([str(binary)], check=True, timeout=30)


if __name__ == "__main__":
    main()
