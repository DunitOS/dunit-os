#!/usr/bin/env python3
"""Exercise the actual bounded shared-page CAS algorithm on host threads."""
from pathlib import Path
import subprocess
import tempfile
root=Path(__file__).resolve().parents[1]
src=root/"hal/arch/aarch64/secondary_atomic.rs"
with tempfile.TemporaryDirectory() as tmp:
    harness=Path(tmp)/"test.rs"
    harness.write_text(f'#[path="{src}"] mod secondary_atomic;\n')
    exe=Path(tmp)/"test_secondary_atomic"
    subprocess.run(["rustc","--edition=2021","--test",str(harness),"-o",str(exe)],check=True)
    subprocess.run([str(exe)],check=True)
