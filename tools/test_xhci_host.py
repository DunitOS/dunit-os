#!/usr/bin/env python3
"""Run xHCI descriptor, transfer and input-context tests on the host."""

import os
from pathlib import Path
import subprocess
import tempfile


def main():
    source = Path(__file__).resolve().with_suffix(".rs")
    with tempfile.TemporaryDirectory() as directory:
        binary = Path(directory) / "xhci"
        subprocess.run(
            [os.environ.get("RUSTC", "rustc"), "--edition=2021", "--test", "-D", "warnings",
             str(source), "-o", str(binary)],
            check=True,
        )
        subprocess.run([str(binary)], check=True, timeout=30)


if __name__ == "__main__":
    main()
