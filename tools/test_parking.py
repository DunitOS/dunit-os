#!/usr/bin/env python3
"""Actual parking/registry/wait code under deterministic remote notifications."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from dunit_cli import ROOT


class Parking(unittest.TestCase):
    def test_registration_core_and_fifo(self):
        subprocess.run([os.environ.get('PYTHON', 'python3'), str(ROOT / 'tools/test_wait_queue.py')], check=True)

    def test_native_wait_ownership(self):
        with tempfile.TemporaryDirectory() as folder:
            binary = Path(folder) / 'wait-call'
            subprocess.run([os.environ.get('RUSTC', 'rustc'), '--edition=2021', '--test',
                            str(ROOT / 'tools/test_wait_call_host.rs'), '-o', str(binary)], check=True)
            subprocess.run([str(binary)], check=True, timeout=30)

    def test_remote_gap_stale_callback_and_deadlines(self):
        source=(ROOT/'tools/test_parking_host.rs.in').read_text()
        for name,path in [('ARCH','kernel/src/arch/mod.rs'),('ADMISSION','kernel/src/execution_admission.rs'),('LIFECYCLE','kernel/src/task_lifecycle.rs'),('SYNC','kernel/src/sync.rs'),('REGISTRY','kernel/src/process/registry.rs'),
                          ('WAIT','kernel/src/process/wait_queue.rs'),('WAIT_CORE','kernel/src/clock/wait_registry.rs'),('PARKING','kernel/src/process/parking.rs'),
                          ('WAIT_CALL','kernel/src/process/wait_call.rs'),('NATIVE_CALL','kernel/src/native_call.rs')]:
            source=source.replace('@'+name+'@',json.dumps(str(ROOT/path)))
        with tempfile.TemporaryDirectory() as folder:
            path=Path(folder)/'parking.rs';path.write_text(source)
            subprocess.run([os.environ.get('RUSTC','rustc'),'--edition=2021',str(path),'-O','-o',str(path.with_suffix(''))],check=True)
            subprocess.run([str(path.with_suffix(''))],check=True,timeout=30)


if __name__=='__main__':
    unittest.main()
