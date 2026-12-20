"""Private network smoke activation uses exact, bounded boot options."""
from argparse import Namespace
import ctypes
from pathlib import Path
import subprocess
import tempfile
import unittest

from dunit_cli import ROOT
from qemu_test import NET_NIC_MODELS, network_peer_arguments, network_test_config, run


class NetworkConfiguration(unittest.TestCase):
    def test_peer_model_uses_local_backend_and_expected_hardware_options(self):
        endpoint = "127.0.0.1:30000"
        for model in NET_NIC_MODELS:
            with self.subTest(model=model):
                options = ",disable-modern=on,disable-legacy=off" if model == "virtio-net-pci" else ""
                self.assertEqual(network_peer_arguments(model, (endpoint,)), [
                    "-nic", "none", "-netdev", f"socket,id=dunit-test,connect={endpoint}",
                    "-device", f"{model},netdev=dunit-test,mac=52:54:00:12:34:56{options}",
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
        source = (ROOT / 'hal/src/boot_main.c').read_text()
        start = source.index('static int cmdline_has_token(')
        # Stop at the parser's top-level closing brace, not a later HAL declaration.
        end = source.index('\n}\n', start) + len('\n}')
        actual = source[start:end]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            c = root / 'options.c'
            c.write_text(actual + '\nint check(const char *line) {\n'
                         'return cmdline_has_token(line,"net_irq_test=1"); }\n')
            library = root / 'options.so'
            subprocess.run(['cc', '-shared', '-fPIC', '-Wall', '-Wextra', '-Werror',
                            str(c), '-o', str(library)], check=True)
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
