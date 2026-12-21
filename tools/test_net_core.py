#!/usr/bin/env python3
"""Compile/test the actual no_std userspace packet crate without a Cargo cache."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]

if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--filter", action="append", default=[],
                        help="run matching tests only (repeatable)")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='dunit-net-core-') as folder:
        binary = Path(folder) / 'net-core-tests'
        compiler = os.environ.get('RUSTC', 'rustc')
        source = str(ROOT / 'userspace/net-core/src/lib.rs')
        library = Path(folder) / 'libdunit_net_core.rlib'
        subprocess.run([
            compiler, '--edition=2021', '--crate-type=rlib', '--crate-name=dunit_net_core',
            '-Dwarnings', source, '-o', str(library),
        ], check=True)
        subprocess.run([
            compiler, '--edition=2021', '--test', '-O',
            '-Dwarnings', '-Coverflow-checks=yes', '-Cdebug-assertions=yes',
            str(ROOT / 'userspace/net-core/src/lib.rs'), '-o', str(binary),
        ], check=True)
        subprocess.run([str(binary), '--test-threads=1', *args.filter], check=True, timeout=60)
        interface_binary = Path(folder) / 'netd-interface-tests'
        subprocess.run([
            compiler, '--edition=2021', '--test', '-Dwarnings', '-Coverflow-checks=yes',
            '--extern', f'dunit_net_core={library}',
            str(ROOT / 'userspace/system_apps/netd/src/interface.rs'), '-o', str(interface_binary),
        ], check=True)
        subprocess.run([str(interface_binary), *args.filter], check=True, timeout=15)
        handoff = Path(folder) / "handoff.rs"
        errno = ROOT / "userspace/libdunit/src/errno_numbers.rs"
        implementation = ROOT / "userspace/system_apps/netd/src/dns_handoff.rs"
        handoff.write_text(
            "extern crate self as dunit;\n"
            f"#[allow(dead_code)] pub mod errno {{ include!({json.dumps(str(errno))}); }}\n"
            f"#[path = {json.dumps(str(implementation))}] mod dns_handoff;\n",
            encoding="utf-8",
        )
        handoff_binary = Path(folder) / "dns-handoff-tests"
        subprocess.run([
            compiler, '--edition=2021', '--test', '-Dwarnings',
            '--extern', f'dunit_net_core={library}', str(handoff), '-o', str(handoff_binary),
        ], check=True)
        subprocess.run([str(handoff_binary), *args.filter], check=True, timeout=15)
