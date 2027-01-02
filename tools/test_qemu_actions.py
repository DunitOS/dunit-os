import json
import time
import unittest
import tempfile
from pathlib import Path
from unittest.mock import patch
import qemu_test
from qemu_test import run_command_actions
class Serial:
    def __init__(self,text):self.text=text
    def pump(self):pass
class MarkerWaitTests(unittest.TestCase):
    def test_wait_requires_the_requested_occurrence_within_current_command(self):
        run_command_actions(None,Serial('old ready new ready ready'),[{'wait_marker':'ready','occurrences':2}],10,time.monotonic()+1)
        with self.assertRaises(RuntimeError):run_command_actions(None,Serial('ready'),[{'wait_marker':'ready','occurrences':2,'timeout':0}],0,time.monotonic()+1)
    def test_default_remains_one_and_invalid_counts_are_rejected(self):
        run_command_actions(None,Serial('ready'),[{'wait_marker':'ready'}],0,time.monotonic()+1)
        for count in [0,-1,1025,'2']:
            with self.assertRaises(ValueError):run_command_actions(None,Serial('ready'),[{'wait_marker':'ready','occurrences':count}],0,time.monotonic()+1)
class QmpTextAssertionTests(unittest.TestCase):
    def test_exact_native_return_not_qmp_success_is_required(self):
        qmp = qemu_test.Qmp(Path("unused.qmp"))
        action = {"execute": "human-monitor-command", "arguments": {"command-line": "i/b 0xa1"},
                  "expect_return_contains": "0xef"}
        with patch.object(qmp, "execute", return_value={"return": "portb[0x00a1] = 0xef\r\n"}):
            run_command_actions(qmp, Serial(""), [action], 0, time.monotonic() + 1)
        for reply in [{"return": "portb[0x00a1] = 0xe7"}, {"return": {}}, {"return": "unknown command"}]:
            with patch.object(qmp, "execute", return_value=reply), self.assertRaises(RuntimeError):
                run_command_actions(qmp, Serial(""), [action], 0, time.monotonic() + 1)
        with patch.object(qmp, "execute", return_value={"return": "anything"}), self.assertRaises(ValueError):
            run_command_actions(qmp, Serial(""), [dict(action, expect_return_contains="")], 0, time.monotonic() + 1)

class ManifestCaptureTests(unittest.TestCase):
    def test_native_clipboard_dump_uses_writable_checkout_and_publishes_image(self):
        manifest = qemu_test.REPO_ROOT / "tools/sdk_clipboard_markers.json"
        actions = json.loads(manifest.read_text())["run"]["command_actions"]["exec /app/gui_server"]
        captures = [action for action in actions if action.get("execute") == "screendump"]
        self.assertEqual(len(captures), 1)
        action = captures[0]
        self.assertEqual(actions[actions.index(action) - 1]["wait_marker"],
                         "[CLIP] text drop reached controlled model")
        relative = Path(action["arguments"]["filename"])
        self.assertEqual(relative, Path("build/m77-sdk-text-drop.ppm"))
        pixels = b"P6\n1 1\n255\n\xff\x40\x00"
        with tempfile.TemporaryDirectory(prefix="Dunit checkout with spaces ") as folder:
            root = Path(folder)
            target = root / relative
            qmp = qemu_test.Qmp(root / "unused.qmp")

            def capture(command, arguments):
                self.assertEqual(command, "screendump")
                temporary = Path(arguments["filename"])
                self.assertEqual(temporary.parent, target.parent)
                self.assertNotEqual(temporary, target)
                temporary.write_bytes(pixels)
                return {"return": {}}

            with patch.object(qemu_test, "REPO_ROOT", root):
                with patch.object(qmp, "execute", side_effect=capture) as execute:
                    run_command_actions(qmp, Serial(""), [action], 0, time.monotonic() + 1)
                execute.assert_called_once()
                self.assertEqual(target.read_bytes(), pixels)
                self.assertEqual(list(target.parent.iterdir()), [target])
                target.unlink()
                with patch.object(qmp, "execute", return_value={"return": {}}):
                    with self.assertRaisesRegex(RuntimeError, "produced no image"):
                        run_command_actions(qmp, Serial(""), [action], 0, time.monotonic() + 1)
                self.assertEqual(list(target.parent.iterdir()), [])

class DwmReleaseMarkerTests(unittest.TestCase):
    def test_desktop_ready_cannot_hide_boot_shell_rejection(self):
        manifest = qemu_test.REPO_ROOT / "tools/dwm_release_markers.json"
        required, forbidden, _ = qemu_test.load_markers(str(manifest), None, None)
        healthy = "\n".join(required) + "\n"
        self.assertEqual(qemu_test.forbidden_marker_hits(healthy, forbidden), [])
        marker = "gui_server: boot shell rejected"
        fallback = f"{marker} invalid layout; recovering packaged desktop\n"
        serial = healthy.replace("gui_server: shell font loaded", fallback + "gui_server: shell font loaded")
        self.assertTrue(all(text in serial for text in required))
        self.assertEqual(qemu_test.forbidden_marker_hits(serial, forbidden), [marker])

class CanonicalPathMarkerTests(unittest.TestCase):
    def test_realpath_retains_global_failures_and_post_ready_faults(self):
        manifest = qemu_test.REPO_ROOT / "tools/m6_musl_realpath_markers.json"
        required, forbidden, _ = qemu_test.load_markers(str(manifest), None, None)
        ready = "[TERM-007] Starting main loop"
        boot = "[USER-FAULT] intentional boot probe\n[VM-TEST] OK\n"
        result = "\n".join(required) + "\n"
        self.assertEqual(required.count(ready), 1)
        self.assertEqual(qemu_test.forbidden_marker_hits(boot + result, forbidden), [])
        self.assertEqual(qemu_test.forbidden_marker_hits(boot + ready + "\n[USER-FAULT] after ready\n" + result, forbidden), ["[USER-FAULT]"])
        self.assertEqual(qemu_test.forbidden_marker_hits(boot + result + "[USER-FAULT] after realpath\n", forbidden), ["[USER-FAULT]"])
        for marker in ("[PANIC]", "[MUSL-REALPATH] FAIL", "[PROCESS-RUN] VFS handles leaked"):
            with self.subTest(marker=marker):
                self.assertEqual(qemu_test.forbidden_marker_hits(marker + "\n" + boot + result, forbidden), [marker])
        # Ordinary non-smoke builds can still opt into the stricter full-log guard.
        _, strict, _ = qemu_test.load_markers(str(manifest), None, ["[USER-FAULT]"])
        self.assertEqual(qemu_test.forbidden_marker_hits(boot + result, strict), ["[USER-FAULT]"])

class DeveloperImageBuildTests(unittest.TestCase):
    def test_profile_and_overlay_reach_the_existing_make_build(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder);(root/'build').mkdir();image=root/'build/microkernel.iso';image.touch();overlay=root/'overlay';overlay.mkdir()
            with patch.object(qemu_test,'REPO_ROOT',root),patch.object(qemu_test.shutil,'which',return_value='/usr/bin/make'),patch.object(qemu_test.subprocess,'run') as run:
                self.assertEqual(qemu_test.build_iso('limine_sdk_terminal.conf',overlay=overlay,profile='dwm'),image)
                arguments=run.call_args.args[0]
                self.assertIn('IMAGE_PROFILE=dwm',arguments);self.assertIn('LIMINE_CONFIG=limine_sdk_terminal.conf',arguments)
                self.assertIn('INITRD_OVERLAY='+str(overlay.resolve()),arguments)
    def test_release_variant_keeps_its_declared_profile(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder);(root/'build').mkdir();(root/'build/dunit_minimal.iso').touch()
            with patch.object(qemu_test,'REPO_ROOT',root),patch.object(qemu_test.shutil,'which',return_value='/usr/bin/make'),patch.object(qemu_test.subprocess,'run') as run:
                qemu_test.build_iso('ignored.conf',variant='minimal')
                self.assertEqual(run.call_args.args[0],['make','iso-minimal'])

if __name__=='__main__':unittest.main()
