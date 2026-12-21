#!/usr/bin/env python3
"""Positive and negative private-image composition checks using the real packer."""
import hashlib
import struct
import tempfile
import tomllib
import unittest
from argparse import Namespace
from pathlib import Path
from unittest.mock import patch

from image_profile import PROFILES, load_profile
from pack_initrd import collect
from net_browser_private_transport import (
    DNS_HOST, DNS_PORT, INIT, LIMINE_CONFIG, Q_HTTPS, STATIC_PROBES, VIEWER_BODY,
    NetBrowserPeer, Observation, PrivateBrowserPeer, markers, requires_sealed_iso,
    verify_archive, verify_boot_config,
)
from qemu_test import network_peer_arguments
from prepare_net_browser_private_fixture import (
    CASE, CASES, DEVELOPMENT, EXEC, IPV4, MANIFEST, ROOT, ROOTS, prepare,
)


class PrivateFixture(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.worker = self.root / "sample-elf"
        self.worker.write_bytes(
            b"\x7fELF\x02\x01\x01" + bytes(9) + b"\x02\0\x3e\0" + bytes(44)
        )
        self.apps = self.root / "apps"
        self.apps.mkdir()
        # Compose every real release profile with tiny stand-ins for unchanged
        # binaries, then compare the real collection function's output.
        for profile in PROFILES:
            data = load_profile(profile)
            for name in (data["apps"] or []) + data.get("c_apps", []) + data.get("libexec", []):
                (self.apps / name).write_bytes(b"ordinary application")
        self.base = dict(
            userspace_dir=self.apps, assets_dir=ROOT / "assets", services_dir=ROOT / "services",
            exclude=[], config=None, sysroot_dir=None, tcc_dir=None, lua_bin=None, luac_bin=None,
            lua_dir=None, lua_config=None, lua_build_rsp=None, tcc_bin=None,
        )

    def entries(self, profile, overlay=None):
        return dict(collect(Namespace(**self.base, profile=profile, overlay_dir=overlay)))

    def test_only_explicit_overlay_adds_the_sealed_worker_and_never_grants_the_viewer(self):
        stock = {profile: self.entries(profile) for profile in PROFILES}
        manifest = "/" + MANIFEST.as_posix()
        required = {"/" + p.as_posix() for p in (EXEC, CASE, MANIFEST, ROOTS)}
        for entries in stock.values():
            self.assertTrue(required.isdisjoint(entries))
        self.assertNotIn(EXEC.name, (ROOT / "Makefile").read_text())
        for case in CASES:
            with self.subTest(case=case):
                private = self.root / case
                prepare(self.worker, case, private)
                entries = self.entries("dwm", private)
                emitted = {EXEC, CASE, MANIFEST, IPV4} | ({ROOTS} if case == "fetch" else set())
                self.assertEqual(set(entries) - set(stock["dwm"]), {"/" + p.as_posix() for p in emitted})
                self.assertEqual({name: entries[name] for name in stock["dwm"]}, stock["dwm"])
                self.assertEqual(entries["/" + EXEC.as_posix()], self.worker.read_bytes())
                self.assertEqual(entries["/" + CASE.as_posix()], (case + "\n").encode())
                self.assertEqual(tomllib.loads(entries[manifest].decode()), {
                    "name": "browser-private-fixture",
                    "exec": "/" + EXEC.as_posix(),
                    "net_connect": 2,
                    "restart": "never",
                    "critical": False,
                })
                if case == "fetch":
                    self.assertEqual(entries["/" + ROOTS.as_posix()], (
                        DEVELOPMENT / "etc/ssl/roots.dcrt").read_bytes())
                self.assertEqual(entries["/" + IPV4.as_posix()], b"192.0.2.12/24\ndns=192.0.2.1\n\n")
                worker_sha256 = hashlib.sha256(self.worker.read_bytes()).hexdigest()
                verify_archive(entries, case, worker_sha256)
                for other in ({"fetch", "missing-trust", "close"} - {case}):
                    with self.assertRaises(ValueError):
                        verify_archive(entries, other, worker_sha256)
                with self.assertRaises(ValueError):
                    verify_archive(entries, case, "0" * 64)
                with self.assertRaises(ValueError):
                    verify_archive({**entries, "/system/etc/ssl/roots.dcrt": b"legacy"},
                                   case, worker_sha256)
                with self.assertRaises(ValueError):
                    verify_archive({**entries, manifest: b'net_connect = 3'}, case, worker_sha256)
                with self.assertRaises(ValueError):
                    verify_archive({**entries, "/system/boot-services/extra.toml": b"other"},
                                   case, worker_sha256)
                with self.assertRaises(ValueError):
                    verify_archive(stock["dwm"], case, worker_sha256)

    def test_bios_uses_the_canonical_dwm_root_module(self):
        official = (ROOT / "limine_dwm.conf").read_bytes()
        listing = f"'/boot'\n'{LIMINE_CONFIG}'\n'/boot/root-archive.bin'\n"
        verify_boot_config(official, listing)
        for alternate in ("'/limine.conf'", "'/limine/LIMINE.CONF;1'", "'/boot/limine.cfg'"):
            with self.subTest(alternate=alternate), self.assertRaises(ValueError):
                verify_boot_config(official, listing + alternate + "\n")
        with self.assertRaises(ValueError):
            verify_boot_config(official, "'/boot/root-archive.bin'\n")
        with self.assertRaises(ValueError):
            verify_boot_config(official.replace(b"/boot/root-archive.bin", b"/boot/alternate.bin"), listing)

    def test_bad_elf_and_unknown_case_are_rejected_without_writing(self):
        output = self.root / "out"
        with self.assertRaises(ValueError):
            prepare(self.worker, "other", output)
        self.worker.write_bytes(b"not an executable")
        with self.assertRaises(ValueError):
            prepare(self.worker, "fetch", output)
        self.assertFalse(output.exists())

    def test_never_overwrites_or_uses_a_symlink(self):
        output = self.root / "out"
        output.mkdir()
        sentinel = output / "sentinel"
        sentinel.write_bytes(b"original")
        with self.assertRaises(FileExistsError):
            prepare(self.worker, "fetch", output)
        self.assertEqual(list(output.iterdir()), [sentinel])
        self.assertEqual(sentinel.read_bytes(), b"original")
        alias = self.root / "alias"
        alias.symlink_to(self.worker)
        with self.assertRaises(ValueError):
            prepare(alias, "close", self.root / "new")


class WireProof(unittest.TestCase):
    def test_requires_link_plain_expected_get_and_a_completed_reply(self):
        proof = Observation("fetch")
        with self.assertRaisesRegex(ValueError, "static Ethernet"):
            proof.verify()
        proof.link = True
        proof.observe_dns(DNS_HOST, DNS_PORT, Q_HTTPS)
        self.assertTrue(proof.ordinary_response("GET", "/viewer", "https.du.net.test").endswith(VIEWER_BODY))
        with self.assertRaisesRegex(ValueError, "complete HTTPS"):
            proof.verify()
        proof.replies = 1
        self.assertEqual(proof.verify()["http_replies"], 1)
        with self.assertRaisesRegex(ValueError, "unexpected private-session HTTP"):
            proof.ordinary_response("GET", "/viewer", "https.du.net.test")
        with self.assertRaisesRegex(ValueError, "complete HTTPS"):
            proof.verify()

    def test_two_controls_require_live_ethernet_and_zero_dns_or_http(self):
        for case in ("close", "missing-trust"):
            with self.subTest(case=case):
                proof = Observation(case)
                proof.link = True
                self.assertEqual(proof.verify()["dns_queries"], 0)
                with self.assertRaisesRegex(ValueError, "unexpected private-session DNS"):
                    proof.observe_dns(DNS_HOST, DNS_PORT, Q_HTTPS)
                with self.assertRaisesRegex(ValueError, "control emitted"):
                    proof.verify()
                proof = Observation(case)
                proof.link = True
                with self.assertRaisesRegex(ValueError, "unexpected private-session HTTP"):
                    proof.ordinary_response("GET", "/viewer", "https.du.net.test")
                with self.assertRaisesRegex(ValueError, "control emitted"):
                    proof.verify()

    def test_observing_a_reply_is_after_its_sender_succeeds(self):
        peer = PrivateBrowserPeer(Path("unused"), "close")
        with patch.object(NetBrowserPeer, "_send_tcp_chunks", side_effect=OSError):
            with self.assertRaises(OSError):
                peer._send_tcp_chunks(None, None, b"reply", fin=True)
        self.assertEqual(peer.observation.replies, 0)
        with patch.object(NetBrowserPeer, "_send_tcp_chunks"):
            peer._send_tcp_chunks(None, None, b"transport acknowledgement", fin=False)
            self.assertEqual(peer.observation.replies, 0)
            peer._send_tcp_chunks(None, None, b"reply", fin=True)
            self.assertEqual(peer.observation.replies, 1)
        with self.assertRaisesRegex(ValueError, "unexpected bytes"):
            peer._pop_http_request(bytearray(
                b"GET /viewer HTTP/1.1\r\nHost: https.du.net.test\r\n\r\n"
                b"GET /viewer HTTP/1.1\r\nHost: https.du.net.test\r\n\r\n"
            ))

    def test_receipt_requires_remote_eof_and_drains_queued_frames(self):
        class FakeConnection:
            def __init__(self, data):
                self.data = data

            def recv(self, count):
                count = min(count, 7)
                result, self.data = self.data[:count], self.data[count:]
                return result

        frame = STATIC_PROBES[0]
        wire = struct.pack("!I", len(frame)) + frame
        peer = PrivateBrowserPeer(Path("unused"), "close")
        self.assertFalse(peer.wait_drained(0))
        peer._exchange(FakeConnection(wire))
        self.assertTrue(peer.wait_drained(0))
        self.assertEqual(peer._finish_exchange()["stream_drained"], True)

        local_stop = PrivateBrowserPeer(Path("unused"), "close")
        local_stop._stop.set()
        local_stop._exchange(FakeConnection(b""))
        self.assertFalse(local_stop.wait_drained(0))
        self.assertEqual(local_stop._finish_exchange()["stream_drained"], False)
        self.assertIn("clean EOF", local_stop.errors[0])

        truncated = PrivateBrowserPeer(Path("unused"), "close")
        with self.assertRaisesRegex(ValueError, "truncated socket frame"):
            truncated._exchange(FakeConnection(wire + b"\0\x01"))
        self.assertFalse(truncated.wait_drained(0))
        self.assertEqual(truncated._finish_exchange()["stream_drained"], False)
        self.assertEqual(truncated.observation.link, True)

    def test_no_other_topology_actions_or_unpinned_worker_and_required_clean_exit(self):
        options = dict(
            net_browser_private_worker_sha256="a" * 64, iso="private.iso", workdir="private-run",
            build=False, disk=None, build_disk=False, variant=None, uefi=False, scratch_disk=None,
            interactive=False, initrd_overlay=None, qemu_arg=None, net_nic_model=None, cmd=None,
        )
        requires_sealed_iso(Namespace(**options), {})
        for key, value in {
            "net_browser_private_worker_sha256": None, "iso": None, "workdir": None, "build": True,
            "disk": "disk", "build_disk": True, "variant": "dwm", "uefi": True,
            "interactive": True, "initrd_overlay": "other", "qemu_arg": ["-nic", "user"],
            "net_nic_model": "virtio-net-pci", "cmd": ["other"],
        }.items():
            with self.subTest(key=key), self.assertRaises(ValueError):
                requires_sealed_iso(Namespace(**{**options, key: value}), {})
        with self.assertRaises(ValueError):
            requires_sealed_iso(Namespace(**options), {"actions": [{"type_text": "other"}]})
        with self.assertRaisesRegex(ValueError, "attached scratch disk"):
            requires_sealed_iso(Namespace(**{**options, "scratch_disk": 64}), {})
        for bus in ("ahci", "virtio"):
            with self.subTest(scratch_bus=bus), self.assertRaisesRegex(ValueError, "attached scratch disk"):
                requires_sealed_iso(Namespace(**options), {"scratch_disk_mib": 64, "scratch_bus": bus})
        required, forbidden = markers("fetch")
        self.assertEqual(required[-1], INIT + "exited cleanly (code 0)")
        self.assertIn(INIT + "exited code=", forbidden)
        self.assertIn("case=fetch worker and bridge complete", required[-2])
        self.assertEqual(network_peer_arguments("e1000", ("127.0.0.1:1234",)), [
            "-nic", "none", "-netdev", "socket,id=dunit-test,connect=127.0.0.1:1234",
            "-device", "e1000,netdev=dunit-test,mac=52:54:00:12:34:56",
        ])


if __name__ == "__main__":
    unittest.main()
