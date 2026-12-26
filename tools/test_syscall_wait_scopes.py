#!/usr/bin/env python3
"""Run actual poll/wait-set/attached syscall code with IRQ and fault shims."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from dunit_cli import ROOT


class SyscallWaitScopes(unittest.TestCase):
    def test_transactions_faults_and_remote_probe_gap(self):
        source = (ROOT / 'tools/test_syscall_wait_scopes_host.rs.in').read_text()
        native = (ROOT / 'kernel/src/syscall/native_fd.rs').read_text()
        start = native.index('pub(super) fn poll(')
        end = native.index('pub(super) fn map_file(', start)
        poll = native[start:native.rfind('\n}', start, end) + 2]
        source = source.replace('@POLL@', poll)
        # Only the call-scoped WaitSet and capability-packet operations belong
        # to this fixture. Persistent wait sets and fd packets use other paths.
        wait = (ROOT / 'kernel/src/syscall/wait_set.rs').read_text()
        attached = (ROOT / 'kernel/src/syscall/attached_ipc.rs').read_text()
        source = source.replace('@WAIT@', wait[wait.index('use super::*;'):wait.index(
            'pub(super) fn create_persistent(')])
        source = source.replace('@ATTACHED@', attached[attached.index('use super::*;'):attached.index(
            'const MAX_TRANSFER_FDS:')])
        source = source.replace('@ABI@', json.dumps(str(ROOT / 'abi/wait-set/src/lib.rs')))
        source = source.replace('@NATIVE_CALL@', json.dumps(str(ROOT / 'kernel/src/native_call.rs')))
        source = source.replace('@NATIVE_WAIT_SET@', json.dumps(str(ROOT / 'kernel/src/native_wait_set.rs')))
        source = source.replace('@NATIVE_POLL@', json.dumps(str(ROOT / 'kernel/src/native_poll.rs')))
        source = source.replace('@WAIT_CALL@', json.dumps(str(ROOT / 'kernel/src/process/wait_call.rs')))
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'scopes.rs'
            path.write_text(source)
            result = subprocess.run([os.environ.get('RUSTC', 'rustc'), '--edition=2021',
                                     str(path), '-O', '-o', str(path.with_suffix(''))],
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            subprocess.run([str(path.with_suffix(''))], check=True, timeout=30)


if __name__ == '__main__':
    unittest.main()
