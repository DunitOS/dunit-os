"""Boot-scene actions honor their deadlines independently of command budgets."""
import contextlib
import io
import json
import os
from pathlib import Path
import re
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch
import qemu_test


class OvmfTests(unittest.TestCase):
    def setUp(self):
        root = self.enterContext(tempfile.TemporaryDirectory())
        self.root = Path(root)
        self.system = self.root / "system"
        self.system.mkdir()
        self.local = self.root / "local fw,4M"
        self.local.mkdir()
        self.enterContext(patch.dict(os.environ, {}, clear=True))
        self.enterContext(patch.object(qemu_test, "OVMF_DIRECTORIES", (self.system,)))

    def write_pair(self, directory, flavor=0):
        code, variables = (directory / name for name in qemu_test.OVMF_PAIRS[flavor])
        code.write_bytes(b"code")
        variables.write_bytes(b"variables")
        return code, variables

    def test_local_pair_overrides_complete_system_pair(self):
        self.write_pair(self.system)
        local_pair = self.write_pair(self.local, flavor=1)
        os.environ["DUNIT_OVMF_DIR"] = str(self.local)
        self.assertEqual(qemu_test.resolve_ovmf(), local_pair)

    def test_invalid_override_never_falls_back_to_system(self):
        self.write_pair(self.system)
        os.environ["DUNIT_OVMF_DIR"] = str(self.local)
        (self.local / "OVMF_CODE_4M.fd").touch()
        (self.local / "OVMF_VARS.fd").touch()
        with self.assertRaisesRegex(RuntimeError, "No matching OVMF CODE/VARS pair in DUNIT_OVMF_DIR"):
            qemu_test.resolve_ovmf()

    def test_system_lookup_skips_incomplete_pairs_without_mixing(self):
        first = self.system / "OVMF_CODE.4m.fd"
        first.touch()
        (self.local / "OVMF_VARS.4m.fd").touch()
        with patch.object(qemu_test, "OVMF_DIRECTORIES", (self.system, self.local)):
            with self.assertRaisesRegex(RuntimeError, "OVMF firmware not found"):
                qemu_test.resolve_ovmf()
            local_pair = self.write_pair(self.local, flavor=2)
            self.assertEqual(qemu_test.resolve_ovmf(), local_pair)

    def test_pflash_args_escape_commas_and_copy_writable_variables(self):
        code, template = self.write_pair(self.local, flavor=1)
        workdir = self.root / "run,1"
        workdir.mkdir()
        copy = workdir / "ovmf-vars.fd"
        copy.symlink_to(code)
        args = qemu_test.uefi_drive_arguments((code, template), workdir)
        self.assertEqual(args, [
            "-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={str(code).replace(',', ',,')}",
            "-drive", f"if=pflash,format=raw,unit=1,file={str(copy).replace(',', ',,')}",
        ])
        self.assertFalse(copy.is_symlink())
        self.assertEqual(copy.read_bytes(), template.read_bytes())
        copy.write_bytes(b"guest write")
        self.assertEqual(code.read_bytes(), b"code")
        self.assertEqual(template.read_bytes(), b"variables")
        qemu_test.uefi_drive_arguments((code, template), workdir)
        self.assertEqual(copy.read_bytes(), b"variables")


class BootMarkerManifestTests(unittest.TestCase):
    def test_heap_ready_marker_matches_kernel_output(self):
        root = qemu_test.REPO_ROOT
        allocator = (root / "kernel/src/allocator.rs").read_text()
        markers = re.findall(r'serial_write\("(\[HEAP\] OK [^"\\]+)\\r\\n"\)', allocator)
        self.assertEqual(len(markers), 1)
        for stem in ("boot", "net_irq", "net_n0"):
            with self.subTest(manifest=stem):
                manifest = root / "tools" / f"{stem}_markers.json"
                required, _, _ = qemu_test.load_markers(str(manifest), None, None)
                self.assertEqual([marker for marker in required if marker.startswith("[HEAP] OK")], markers)


class BootActionBudgetTests(unittest.TestCase):
    def scenario(self, *, late=20, step_timeout=30, overall=60, command=False,
                 screenshot_error=None, wait_marker='late', action_screenshot=False,
                 log_error=None):
        clock = SimpleNamespace(now=0.0)
        def advance(seconds):
            clock.now += seconds
        serial = Mock()
        serial.text = 'ready\n'
        def pump():
            if clock.now >= late and 'late\n' not in serial.text:
                serial.text += 'late\n'
        serial.pump.side_effect = pump
        serial.wait_for_marker.return_value = True
        actions = [{'wait_marker': wait_marker, 'timeout': step_timeout}]
        if action_screenshot:
            actions.append({'execute': 'screendump', 'arguments': {'filename': 'capture.ppm'}})
        defaults = ({'command_actions': {'exec sample': actions}} if command else {'actions': actions})
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            image = root / 'image.iso'; image.touch()
            markers = root / 'markers.json'
            markers.write_text(json.dumps({'run': defaults, 'required': ['ready', wait_marker], 'forbidden': ['PANIC']}))
            args = SimpleNamespace(workdir=folder, markers_file=str(markers), require_marker=[],
                forbid_marker=[], config=qemu_test.DEFAULT_CONFIG, build=False, build_disk=False,
                disk=None, iso=str(image), initrd_overlay=None,
                cmd=['exec sample'] if command else [], scratch_disk=None,
                scratch_bus='ahci', uefi=False, qemu_arg=[], accel='tcg', mem='64M', interactive=False,
                timeout=overall, boot_timeout=20, ready_marker='ready', post_boot_delay=0,
                cmd_timeout=15, settle=0, linger=0,
                screenshot='nested/capture.ppm' if screenshot_error and not action_screenshot else None)
            process = Mock(returncode=0)
            write_text = Path.write_text
            def persist(path, *args, **kwargs):
                if log_error and path.name == 'qemu-serial.full.log':
                    raise log_error
                return write_text(path, *args, **kwargs)
            with patch.object(qemu_test, 'Qmp') as qmp, patch.object(qemu_test, 'SerialTail', return_value=serial), \
                 patch.object(Path, 'write_text', autospec=True, side_effect=persist), \
                 patch.object(qemu_test, 'build_qemu_command', return_value=['fake-qemu']), \
                 patch.object(qemu_test.subprocess, 'Popen', return_value=process), \
                 patch.object(qemu_test, 'type_command'), \
                 patch.object(qemu_test.time, 'monotonic', side_effect=lambda: clock.now), \
                 patch.object(qemu_test.time, 'sleep', side_effect=advance), \
                 contextlib.redirect_stderr(io.StringIO()):
                qmp.return_value.screendump.side_effect = screenshot_error
                result = qemu_test.run(args)
            self.assertTrue(process.wait.called)
            if log_error is None:
                self.assertEqual(result.full_serial_log, str(root / 'qemu-serial.full.log'))
                self.assertEqual(Path(result.full_serial_log).read_text(), serial.text)
        return result, clock.now

    def test_boot_marker_after_default_command_budget_still_passes(self):
        result, elapsed = self.scenario()
        self.assertTrue(result.ok, result.reason)
        self.assertGreaterEqual(elapsed, 20)

    def test_individual_marker_timeout_still_fails(self):
        result, elapsed = self.scenario(step_timeout=5)
        self.assertFalse(result.ok)
        self.assertLess(elapsed, 6)

    def test_overall_run_deadline_still_caps_boot_actions(self):
        result, elapsed = self.scenario(late=40, step_timeout=50, overall=25)
        self.assertFalse(result.ok)
        self.assertLess(elapsed, 26)

    def test_command_actions_keep_their_command_budget(self):
        result, elapsed = self.scenario(command=True)
        self.assertFalse(result.ok)
        self.assertLess(elapsed, 16)

    def test_boot_actions_can_wait_for_the_already_observed_ready_marker(self):
        result, elapsed = self.scenario(wait_marker='ready')
        self.assertTrue(result.ok, result.reason)
        self.assertLess(elapsed, 1)

    def test_command_actions_cannot_reuse_the_boot_ready_marker(self):
        result, _ = self.scenario(command=True, wait_marker='ready')
        self.assertFalse(result.ok)

    def test_failed_requested_screenshot_fails_run_despite_good_markers(self):
        result, _ = self.scenario(screenshot_error=RuntimeError('capture rejected'))
        self.assertFalse(result.ok)
        self.assertEqual(result.missing_markers, [])
        self.assertIn('capture rejected', result.reason)
        self.assertIsNone(result.screenshot)

    def test_failed_action_screenshot_fails_run_despite_good_markers(self):
        result, _ = self.scenario(action_screenshot=True,
                                  screenshot_error=RuntimeError('capture missing'))
        self.assertFalse(result.ok)
        self.assertEqual(result.missing_markers, [])
        self.assertIn('capture missing', result.reason)

    def test_summary_reports_this_runs_persisted_log(self):
        result, _ = self.scenario()
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            qemu_test.print_human(result)
        self.assertIn(f'Serial log: {result.full_serial_log}', output.getvalue())
        self.assertNotIn('Serial log: build/qemu-serial.full.log', output.getvalue())

    def test_log_write_failure_fails_run_despite_good_markers(self):
        result, _ = self.scenario(log_error=OSError('disk full'))
        self.assertFalse(result.ok)
        self.assertEqual(result.missing_markers, [])
        self.assertIsNone(result.full_serial_log)
        self.assertIn('cannot save full serial log: disk full', result.reason)


if __name__ == '__main__':
    unittest.main()
