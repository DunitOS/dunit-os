#!/usr/bin/env python3
"""Test actual Ethernet controller code with host register and DMA fixtures."""
import os
from pathlib import Path
import subprocess
import tempfile
from dunit_cli import ROOT

if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as folder:
        source = Path(folder) / 'net.rs'
        source.write_text((ROOT / 'tools/test_net_host.rs.in').read_text().replace('@ROOT@', str(ROOT)))
        binary = source.with_suffix('')
        rustc = os.environ.get('RUSTC', 'rustc')
        wire = Path(folder) / 'libdunit_packet_abi.rlib'
        subprocess.run([rustc, '--edition=2021', '--crate-type', 'lib', '--crate-name', 'dunit_packet_abi',
                        str(ROOT / 'abi/packet/src/lib.rs'), '-o', str(wire)], check=True)
        test_flags = [rustc, '--edition=2021', '--test', '-O', '--extern', f'dunit_packet_abi={wire}']
        subprocess.run([*test_flags, str(source), '-o', str(binary)], check=True)
        subprocess.run([str(binary), '--test-threads=1'], check=True, timeout=60)
        for fixture in (
            'test_net_discovery_host.rs',
            'test_rtl8139_host.rs',
            'test_rtl8168_regs_host.rs',
            'test_rtl8168_rings_host.rs',
            'test_virtio_net_host.rs',
        ):
            subprocess.run([*test_flags, str(ROOT / 'tools' / fixture), '-o', str(binary)], check=True)
            subprocess.run([str(binary), '--test-threads=1'], check=True, timeout=30)
