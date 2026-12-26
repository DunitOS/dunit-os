#!/usr/bin/env python3
"""Exercise the actual shared bounded AP mailbox compute logic on host."""
from pathlib import Path
import subprocess
import tempfile

root=Path(__file__).resolve().parents[1]
src=root/"hal/arch/aarch64/secondary_compute.rs"
with tempfile.TemporaryDirectory() as tmp:
    harness=Path(tmp)/"test.rs"
    harness.write_text(f'#[path="{src}"] mod secondary_compute;\n')
    exe=Path(tmp)/"test_secondary_compute"
    subprocess.run(["rustc","--edition=2021","--test",str(harness),"-o",str(exe)],check=True)
    subprocess.run([str(exe)],check=True)
