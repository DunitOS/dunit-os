#!/usr/bin/env python3
"""Check the stock DWM network gate's proof requirements without QEMU."""
import unittest
from pathlib import Path

from test_dwm_release_network import (
    CONFLICT_STAGE, DENIAL, DISCOVERY_STAGES, FOOTER, LEASE_STAGES, PRESENT, PROMPT,
    launch_flags, manifest, verify_peer, verify_terminal, viewer_launcher_index,
)


class NetworkProof(unittest.TestCase):
    def test_the_stock_browser_row_uses_the_bare_parser_default(self):
        root = Path(__file__).resolve().parents[1]
        default = (root / "assets/dwm/default.toml").read_bytes()
        desktop_path = "/system/share/dwm/default.toml"
        entries = {"/app/gui_browser": b"installed Viewer", desktop_path: default}
        expected = viewer_launcher_index(entries)
        table = b"[application.gui_browser]"
        for spelling in (b"gui_browser", b"/app/gui_browser"):
            entries[desktop_path] = default.replace(table, table + b'\nexec = "' + spelling + b'"')
            self.assertEqual(viewer_launcher_index(entries), expected)
        for override in (b'exec = "./gui_browser"', b'arguments = ["--other"]'):
            entries[desktop_path] = default.replace(table, table + b"\n" + override)
            with self.assertRaises(RuntimeError):
                viewer_launcher_index(entries)

    def test_only_local_or_no_nic_and_no_overlay_or_shell_injection(self):
        for firmware in ("bios", "uefi"):
            for nic in ("e1000", "none"):
                with self.subTest(firmware=firmware, nic=nic):
                    flags = launch_flags(firmware, nic)
                    expected = ["--net-dhcp", "--net-nic-model", "e1000"] if nic == "e1000" else [
                        "--qemu-arg=-nic", "--qemu-arg=none"
                    ]
                    if firmware == "uefi" and nic == "e1000":
                        expected += ["--qemu-arg=-global", "--qemu-arg=e1000.romfile="]
                    self.assertEqual(flags, expected + (["--uefi"] if firmware == "uefi" else []))
                    run = manifest(Path("/disposable"), firmware, nic)["run"]
                    self.assertEqual(set(run), {"actions"})
                    text = [step["type_text"] for step in run["actions"] if "type_text" in step]
                    self.assertEqual(text, ["nmcli diagnose", f"echo {FOOTER}"])

    def test_positive_peer_cannot_omit_wire_route_and_negative_has_no_peer(self):
        stages = [*DISCOVERY_STAGES, CONFLICT_STAGE, *LEASE_STAGES]
        result = {"ok": True, "errors": [], "transport": "localhost-tcp-qemu-socket", "lease_stages": stages}
        self.assertEqual(verify_peer(result, "e1000"), stages)
        self.assertEqual(verify_peer(None, "none"), [])
        for bad in (None, {**result, "transport": "other"}, {**result, "errors": ["mock"]},
                    {**result, "lease_stages": [stage for stage in stages if "classless" not in stage]}):
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                verify_peer(bad, "e1000")
        with self.assertRaises(RuntimeError):
            verify_peer(result, "none")

    transcript = (f"{PRESENT}\n[STDOUT] {PROMPT} \n[SPAWN] ready pid=41\n[STDERR] {DENIAL}\n"
                  f"[PROCESS-RUN] exited pid=41 code=1\n[WAIT] pid=41 kind=0 code=1\n"
                  f"[STDOUT] {DENIAL}\n[STDOUT] {PROMPT} \n[STDOUT] {FOOTER}\n")

    def test_exact_permission_message_relay_shell_survival_and_process_exit(self):
        self.assertEqual(verify_terminal(self.transcript), 41)
        for bad in (self.transcript.replace(PRESENT, ""),
                    self.transcript.replace(f"[STDOUT] {FOOTER}", f"[STDOUT] echo {FOOTER}"),
                    self.transcript.replace(f"[STDOUT] {DENIAL}", f"[STDERR] {DENIAL}"),
                    self.transcript.replace("[SPAWN] ready pid=41", "[SPAWN] ready pid=40"),
                    self.transcript.replace("kind=0 code=1", "kind=1 code=1"),
                    self.transcript.replace("exited pid=41 code=1", "exited pid=41 code=0"),
                    self.transcript + f"[SPAWN] ready pid=41\n[STDOUT] {DENIAL}\n",
                    ):
            if bad.startswith(self.transcript):  # After the foreground scene is irrelevant.
                self.assertEqual(verify_terminal(bad), 41)
            else:
                with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                    verify_terminal(bad)


if __name__ == "__main__":
    unittest.main()
