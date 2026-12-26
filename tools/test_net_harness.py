"""Private network smoke activation uses exact, bounded boot options."""
from argparse import Namespace
import ctypes
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

from dunit_cli import ROOT
from qemu_test import NET_NIC_MODELS, network_peer_arguments, network_test_config, run, trusted_entropy_arguments


class NetworkConfiguration(unittest.TestCase):
    def test_trusted_entropy_is_explicit_single_real_provider(self):
        self.assertEqual(trusted_entropy_arguments(["-nic", "none"], "x86_64"), [
            "-nic", "none", "-object", "rng-random,id=dunit-test-entropy,filename=/dev/urandom",
            "-device", "virtio-rng-pci,rng=dunit-test-entropy",
        ])
        with self.assertRaisesRegex(ValueError, "single RNG"):
            trusted_entropy_arguments(["-device", "virtio-rng-pci"], "x86_64")
        with self.assertRaisesRegex(ValueError, "x86_64"):
            trusted_entropy_arguments([], "aarch64")

    def test_peer_model_uses_local_backend_and_expected_hardware_options(self):
        endpoint = "127.0.0.1:30000"
        for model in NET_NIC_MODELS:
            with self.subTest(model=model):
                options = {"virtio-net-pci": ",disable-modern=on,disable-legacy=off", "virtio-net-pci-modern": ",disable-modern=off,disable-legacy=on"}.get(model, "")
                device = "virtio-net-pci" if model == "virtio-net-pci-modern" else model
                self.assertEqual(network_peer_arguments(model, (endpoint,)), [
                    "-nic", "none", "-netdev", f"socket,id=dunit-test,connect={endpoint}",
                    "-device", f"{device},netdev=dunit-test,mac=52:54:00:12:34:56{options}",
                ])

    def test_dual_peer_uses_distinct_backends_mac_addresses_and_device_ids(self):
        arguments = network_peer_arguments("e1000e", ("127.0.0.1:30000", "127.0.0.1:30001"))
        self.assertEqual(arguments, [
            "-nic", "none",
            "-netdev", "socket,id=dunit-test0,connect=127.0.0.1:30000",
            "-device", "e1000e,id=dunit-nic0,netdev=dunit-test0,mac=52:54:00:12:34:56",
            "-netdev", "socket,id=dunit-test1,connect=127.0.0.1:30001",
            "-device", "e1000e,id=dunit-nic1,netdev=dunit-test1,mac=52:54:00:12:34:57",
        ])

    def test_nic_constraints_are_checked_before_build_or_peer_creation(self):
        with tempfile.TemporaryDirectory() as directory:
            base = dict(workdir=directory, markers_file=None, require_marker=[], forbid_marker=[],
                        variant=None, disk=None, interactive=False, build_disk=False, qemu_arg=[])
            cases = [
                (dict(net_nic_model="rtl8139"), "requires an isolated network test peer"),
                (dict(net_test=True, net_nic_model="e1000e"), "requires the 82540EM"),
                (dict(net_live=True, qemu_arg=["-nic", "user"]), "peer owns"),
                (dict(net_live=True, qemu_arg=["-netdev=socket,id=user"]), "peer owns"),
                (dict(net_ipv6=True, qemu_arg=["--netdev", "socket,id=user"]), "peer owns"),
                (dict(net_ipv6=True, qemu_arg=["-device", "rtl8139"]), "peer owns"),
                (dict(net_dhcp_link_recovery=True, net_link_recovery=True), "choose one network test peer"),
                (dict(net_dhcp_link_recovery=True, qemu_arg=["-netdev", "socket,id=user"]), "peer owns"),
            ]
            for options, message in cases:
                with self.subTest(options=options), self.assertRaisesRegex(ValueError, message):
                    run(Namespace(**(base | options)))

    def test_preserves_smoke_identity_and_original_configuration(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'limine_test_terminal.conf'
            text = '/test\n    cmdline: mode=terminal other=1\n'
            source.write_text(text)
            result = Path(network_test_config(str(source), root / 'run'))
            self.assertEqual(result.name, source.name)
            self.assertEqual(source.read_text(), text)
            self.assertIn('cmdline: mode=terminal other=1 net_irq_test=1', result.read_text())
            result = Path(network_test_config(str(result), root / 'run'))
            self.assertEqual(result.read_text().count('net_irq_test=1'), 1)

    def test_rejects_production_ambiguous_and_conflicting_activation(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name, text in [
                ('limine.conf', 'cmdline: mode=terminal\n'),
                ('limine_test_terminal.conf', 'protocol: limine\n'),
                ('limine_test_terminal.conf', 'cmdline: a\ncmdline: b\n'),
                ('limine_test_terminal.conf', 'cmdline: net_irq_test=0\n'),
            ]:
                source = root / name
                source.write_text(text)
                with self.assertRaises(ValueError):
                    network_test_config(str(source), root / 'run')

    def test_actual_hal_parser_requires_an_exact_bounded_token(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            rust = root / 'options.rs'
            parser = ROOT / 'kernel/src/arch/x86_64/boot_options.rs'
            rust.write_text(f'#[allow(dead_code)] #[path = "{parser}"] mod boot_options;\n'
                            '#[no_mangle] pub unsafe extern "C" fn check(line:*const u8)->i32 {\n'
                            '  i32::from(boot_options::cmdline_has_token(boot_options::bounded_cmdline(line), b"net_irq_test=1"))\n}\n')
            library = root / 'options.so'
            subprocess.run([os.environ.get('RUSTC', 'rustc'), '--edition=2021',
                            '--crate-type', 'cdylib', '-O', str(rust), '-o', str(library)], check=True)
            check = ctypes.CDLL(str(library)).check
            check.argtypes = [ctypes.c_char_p]
            for text in [b'net_irq_test=1', b'mode=terminal net_irq_test=1 other=0',
                         b'\t net_irq_test=1\t']:
                self.assertEqual(check(text), 1, text)
            for text in [None, b'', b'no_net_irq_test=1', b'net_irq_test=10',
                         b'net_irq_test=1suffix', b'x=net_irq_test=1', b'x' * 4096,
                         b'x' * 4090 + b' net_irq_test=1']:
                self.assertEqual(check(text), 0, text)


if __name__ == '__main__':
    unittest.main()
