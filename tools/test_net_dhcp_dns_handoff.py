#!/usr/bin/env python3
"""Scripted local Ethernet/serial/harness only; no socket or VM."""
from collections import deque
from io import BytesIO
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
from threading import Event, Thread
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import qemu_test
from net_dhcp_dns_handoff import (
    ALL_ROUTERS, BOOT, DNS_B, LEASE_A_READY, LEASE_B_READY, LINK_LOCAL, PENDING, QUESTION, REAPED, RENEW,
    SERIAL, STAGES, STDOUT, TTL, WITHDRAWN, DhcpDnsPeer, verify_serial, wait_withdrawn,
)
from net_dhcp_transport import (
    ACK, ARP, ARP_HEADER, BROADCAST_MAC, DISCOVER, DNS, FIRST, IPV4, NAK,
    OFFER, REQUEST, SECOND, SERVER, ZERO, ipv4, option, options, pseudo,
)
from net_test_transport import GUEST_MAC, HOST_MAC, checksum
from test_net_dhcp_transport import client, guest_frame

ROOT = Path(__file__).resolve().parents[1]
MARKERS = ROOT / "tools/net_dhcp_dns_handoff_markers.json"


def select(xid, address):
    return client(REQUEST, xid, selectors=option(50, address) + option(54, SERVER))


def renew(xid):
    return client(REQUEST, xid, FIRST, SERVER, option(55, b"\x01\x79\x03\x06"))


def icmp(guest, sequence, text):
    payload = struct.pack("!BBHHH", 8, 0, 0, 12, sequence) + text
    payload = payload[:2] + struct.pack("!H", checksum(payload)) + payload[4:]
    return guest_frame(HOST_MAC, IPV4, ipv4(1, guest, SERVER, payload))


def dns(guest, server, question=QUESTION):
    query = struct.pack("!6H", 132, 0x0100, 1, 0, 0, 0) + question
    payload = struct.pack("!4H", 43010, 53, 8 + len(query), 0) + query
    check = checksum(pseudo(guest, server, len(payload)) + payload) or 0xffff
    payload = payload[:6] + struct.pack("!H", check) + payload[8:]
    return guest_frame(HOST_MAC, IPV4, ipv4(17, guest, server, payload))


def arp_request(source, target):
    return guest_frame(BROADCAST_MAC, ARP, ARP_HEADER + b"\0\x01"
                       + GUEST_MAC + source + bytes(6) + target)


def acd_ready(candidate, ready, *, early=True):
    claim = arp_request(candidate, candidate)
    ordinary_ready = [arp_request(candidate, SERVER), icmp(candidate, *ready)]
    tail = [*ordinary_ready, claim] if early else [claim, *ordinary_ready]
    return [arp_request(ZERO, candidate)] * 3 + [claim, *tail]


def expected_frames(*, early=True):
    return [
        client(DISCOVER, 100), client(DISCOVER, 100), select(100, FIRST),
        *acd_ready(FIRST, LEASE_A_READY, early=early),
        arp_request(FIRST, DNS), dns(FIRST, DNS),
        icmp(FIRST, 1, b"handoff-renewed"), renew(101),
        renew(102), icmp(FIRST, 2, b"handoff-change"),
        dns(FIRST, DNS, PENDING), arp_request(FIRST, DNS_B), dns(FIRST, DNS_B),
        renew(103),
        client(DISCOVER, 104), select(104, SECOND), *acd_ready(SECOND, LEASE_B_READY, early=early),
        arp_request(SECOND, DNS_B), dns(SECOND, DNS_B), icmp(SECOND, 3, b"handoff-complete"),
    ]


def logs(*lines):
    return "".join(f"{STDOUT}{line}\r\n" for line in lines)


def qualified_log(lines=SERIAL, *, pid=41, exit_pid=41, wait_pid=41, code=0):
    out = []
    for line in lines:
        if line == BOOT:
            out.append(logs(line, "[INIT] netd: network grant delivered",
                            "[INIT] net-acceptance-test: network grant delivered",
                            f"[INIT] net-acceptance-test: spawn pid={pid}"))
        elif line == REAPED:
            out.append(f"[PROCESS-RUN] exited pid={exit_pid} code={code}\r\n"
                       f"[WAIT] pid={wait_pid} kind=0 code=0\r\n" + logs(line))
        else:
            out.append(logs(line))
    return "".join(out)


class ReadStream:
    def __init__(self, data, permit_eof=None):
        self.data = BytesIO(data)
        self.permit_eof = permit_eof

    def recv(self, size):
        data = self.data.read(size)
        if not data and self.permit_eof is not None and not self.permit_eof.wait(2):
            raise ValueError("scripted peer did not close in time")
        return data


def framed(frame):
    return struct.pack("!I", len(frame)) + frame


def harmless_rs():
    data = b"\x85\0" + bytes(6) + b"\x01\x01" + GUEST_MAC
    check = checksum(LINK_LOCAL + ALL_ROUTERS + struct.pack("!II", len(data), 58) + data)
    data = data[:2] + struct.pack("!H", check) + data[4:]
    packet = struct.pack("!IHBB16s16s", 0x60000000, len(data), 58, 255, LINK_LOCAL, ALL_ROUTERS)
    return guest_frame(b"\x33\x33" + ALL_ROUTERS[-4:], b"\x86\xdd", packet + data)


class Script(DhcpDnsPeer):
    def __init__(self, packets=None):
        super().__init__(Path("."), Path("unused"))
        self.packets = deque(expected_frames() if packets is None else packets)
        self.sent = []
        self.wire = []

    def _receive(self, _):
        if not self.packets:
            raise ValueError("script ended before wire proof")
        frame = self.packets.popleft()
        self.wire.append(("rx", frame))
        return frame

    def _send(self, _, frame):
        self.sent.append(frame)
        self.wire.append(("tx", frame))

    def _settle_initial_link(self):
        return True


class HandoffTest(unittest.TestCase):
    def test_exact_wire_lease_option6_answers_ttl_and_one_held_lookup(self):
        peer = Script()
        with patch("net_dhcp_dns_handoff.wait_withdrawn", return_value=True) as withdraw:
            peer._exchange(ReadStream(b""))
        withdraw.assert_called_once()
        self.assertTrue(peer.wait_complete(0))
        self.assertTrue(peer.wait_drained(0))
        self.assertFalse(peer.packets)
        result = peer._finish_exchange()
        self.assertFalse(peer.errors)
        self.assertEqual(result["handoff_stages"], list(STAGES))
        self.assertEqual((result["acd_probes"], result["acd_announcements"]), (6, 4))
        for index, (address, ready, server) in enumerate((
            (FIRST, LEASE_A_READY, DNS), (SECOND, LEASE_B_READY, DNS_B),
        )):
            seq, payload = ready
            self.assertEqual(result["lease_readiness"][index], {
                "client": ".".join(map(str, address)), "icmp_sequence": seq,
                "announcements": 2, "order": "ready-then-announcement",
            })
            claim = [i for i, event in enumerate(peer.wire) if event == ("rx", arp_request(address, address))]
            self.assertEqual(len(claim), 2)
            who_has = peer.wire.index(("rx", arp_request(address, SERVER)))
            request = peer.wire.index(("rx", icmp(address, *ready)))
            dns_index = peer.wire.index(("rx", dns(address, server)))
            replies = [i for i, (direction, frame) in enumerate(peer.wire)
                       if direction == "tx" and frame[12:14] == IPV4 and frame[23] == 1
                       and frame[26:34] == SERVER + address and frame[34:36] == b"\0\0"
                       and int.from_bytes(frame[40:42], "big") == seq and frame[42:].startswith(payload)]
            self.assertEqual(len(replies), 1)
            self.assertTrue(claim[0] < who_has < request < claim[1] < replies[0] < dns_index)
        self.assertEqual(result["dns_transactions"], [
            dict(client="192.0.2.2", server="192.0.2.53", name="handoff.test", answer="192.0.2.70"),
            dict(client="192.0.2.2", server="192.0.2.53", name="pending.handoff.test", answer=None),
            dict(client="192.0.2.2", server="192.0.2.54", name="handoff.test", answer="192.0.2.71"),
            dict(client="192.0.2.3", server="192.0.2.54", name="handoff.test", answer="192.0.2.71"),
        ])
        dhcp, answers = [], []
        for frame in peer.sent:
            if frame[12:14] != IPV4 or frame[23] != 17:
                continue
            size = int.from_bytes(frame[16:18], "big") - 20
            udp = frame[34:34 + size]
            src, dst = frame[26:30], frame[30:34]
            self.assertEqual(checksum(pseudo(src, dst, size) + udp), 0)
            port = int.from_bytes(udp[:2], "big")
            if port == 67:
                opts = options(udp[248:])
                dhcp.append((opts[53][0], opts.get(6)))
            else:
                self.assertEqual(port, 53)
                self.assertEqual(udp[20:20 + len(QUESTION)], QUESTION)
                self.assertEqual(int.from_bytes(udp[-10:-6], "big"), TTL)
                answers.append((src, dst, udp[-1]))
        self.assertEqual(dhcp, [
            (OFFER, DNS), (ACK, DNS), (ACK, DNS), (ACK, DNS_B), (NAK, None),
            (OFFER, DNS_B), (ACK, DNS_B),
        ])
        self.assertEqual(answers, [(DNS, FIRST, 70), (DNS_B, FIRST, 71), (DNS_B, SECOND, 71)])

    def test_both_announcements_can_precede_the_scoped_readiness_request(self):
        peer = Script(expected_frames(early=False))
        with patch("net_dhcp_dns_handoff.wait_withdrawn", return_value=True):
            peer._exchange(ReadStream(b""))
        receipt = peer._finish_exchange()
        self.assertFalse(peer.errors)
        self.assertEqual([proof["order"] for proof in receipt["lease_readiness"]],
                         ["announcement-then-ready"] * 2)

    def test_readiness_rejects_missing_second_announcement_or_other_frames(self):
        claim = arp_request(FIRST, FIRST)
        ready = icmp(FIRST, *LEASE_A_READY)
        for label in ("missing second", "foreign ARP", "wrong ICMP", "duplicate ICMP", "early DNS"):
            inputs = expected_frames()
            index = inputs.index(ready)
            if label == "missing second":
                self.assertEqual(inputs.pop(index + 1), claim)
            elif label == "foreign ARP":
                inputs[index - 1] = arp_request(FIRST, DNS)
            elif label == "wrong ICMP":
                inputs[index] = icmp(SECOND, *LEASE_A_READY)
            elif label == "duplicate ICMP":
                inputs.insert(index + 1, ready)
            else:
                inputs.insert(index, dns(FIRST, DNS))
            with self.subTest(case=label), patch("net_dhcp_dns_handoff.wait_withdrawn", return_value=True):
                peer = Script(inputs)
                with self.assertRaises(ValueError):
                    peer._exchange(ReadStream(b""))
                self.assertFalse(peer.wait_complete(0))
                self.assertFalse(peer._lease_readiness)

    def test_extra_cache_query_old_server_query_and_query_while_withdrawn_fail(self):
        for needle, before in [
            (renew(102), dns(FIRST, DNS)),
            (dns(FIRST, DNS_B), dns(FIRST, DNS)),
            (client(DISCOVER, 104), dns(FIRST, DNS_B)),
        ]:
            with self.subTest(phase=needle), patch("net_dhcp_dns_handoff.wait_withdrawn", return_value=True):
                frames = expected_frames()
                frames.insert(frames.index(needle), before)
                peer = Script(frames)
                with self.assertRaises(ValueError):
                    peer._exchange(ReadStream(b""))
                self.assertFalse(peer.wait_drained(0))

    def test_withdrawal_receipt_is_required_before_next_offer(self):
        peer = Script()
        with patch("net_dhcp_dns_handoff.wait_withdrawn", return_value=False):
            with self.assertRaisesRegex(ValueError, "missing actual guest withdrawal receipt"):
                peer._exchange(ReadStream(b""))
        self.assertEqual(peer.packets[0], client(DISCOVER, 104))

    def test_only_ordered_real_markers_and_exact_pid_reap_pass(self):
        self.assertEqual(verify_serial(qualified_log()), 41)
        wrong = list(SERIAL)
        wrong[3], wrong[4] = wrong[4], wrong[3]
        for serial in [
            qualified_log(wrong), qualified_log(SERIAL[:-1]), qualified_log() + logs(RENEW),
            qualified_log(exit_pid=42), qualified_log(wait_pid=42), qualified_log(code=1),
            qualified_log() + logs("[NET-DHCP-DNS] FAIL ordinary check"),
        ]:
            with self.subTest(receipt=serial[-110:]), self.assertRaises(ValueError):
                verify_serial(serial)

    def test_withdrawal_wait_requires_complete_exact_stdout(self):
        with tempfile.TemporaryDirectory() as work:
            serial = Path(work) / "serial"
            serial.write_text(WITHDRAWN + "\n" + STDOUT + WITHDRAWN)
            self.assertFalse(wait_withdrawn(serial, Event(), 0.001))
            serial.write_text(logs(WITHDRAWN))
            self.assertTrue(wait_withdrawn(serial, Event()))

    def test_remote_eof_and_ordinary_trailing_control_are_distinct(self):
        peer = Script()
        closing = Event()
        stream = ReadStream(framed(harmless_rs()), closing)
        with patch("net_dhcp_dns_handoff.wait_withdrawn", return_value=True):
            reader = Thread(target=peer._exchange, args=(stream,))
            reader.start()
            try:
                self.assertTrue(peer.wait_complete(2))
                self.assertFalse(peer.wait_drained(0.01))
                self.assertTrue(reader.is_alive())
            finally:
                closing.set()
                reader.join(2)
        self.assertFalse(reader.is_alive())
        self.assertTrue(peer.wait_drained(0))
        self.assertEqual(peer._finish_exchange()["closing_ethernet"], ["ipv6-router-solicitation"])

    def test_extra_dns_truncated_eof_and_local_shutdown_do_not_pass(self):
        for wire in (framed(dns(SECOND, DNS_B)), framed(harmless_rs())[:-1], b"\0\0"):
            with self.subTest(size=len(wire)), patch("net_dhcp_dns_handoff.wait_withdrawn", return_value=True):
                peer = Script()
                with self.assertRaises(ValueError):
                    peer._exchange(ReadStream(wire))
                self.assertTrue(peer.wait_complete(0))
                self.assertFalse(peer.wait_drained(0))
        stopped = Script([])
        stopped._stop.set()
        stopped._drain(ReadStream(b""))
        self.assertFalse(stopped.wait_drained(0))

    def test_exact_fixture_existing_developer_grant(self):
        fixtures = ROOT / "tests" / "fixtures"
        base = fixtures / "net-acceptance" / "system" / "boot-services"
        overlay = fixtures / "net-dhcp-dns-handoff"
        new = overlay / "system" / "boot-services"
        manifest = "net-acceptance-test.toml"
        self.assertEqual((base / manifest).read_bytes(), (new / manifest).read_bytes())
        self.assertEqual({f.relative_to(overlay).as_posix() for f in overlay.rglob("*") if f.is_file()},
                         {"system/boot-services/" + manifest,
                          "system/boot-services/net-dhcp-dns-handoff-v1"})

    def test_actual_runner_rejects_noncanonical_launch_before_build_or_vm(self):
        prefix = [sys.executable, "-B", "tools/qemu_test.py", "--markers-file", str(MARKERS)]
        with tempfile.TemporaryDirectory() as work:
            cases = [
                (["--iso", "unused.iso"], "explicit workdir"),
                (["--iso", "unused.iso", "--workdir", work, "--net-nic-model", "virtio-net-pci"],
                 "isolated E1000"),
                (["--iso", "unused.iso", "--workdir", work, "--qemu-arg=-netdev"], "isolated E1000"),
                (["--iso", "unused.iso", "--workdir", work, "--net-dhcp"], "one network test peer"),
                (["--build", "--config", "limine.conf", "--workdir", work], "canonical GUI config"),
            ]
            for args, reason in cases:
                with self.subTest(args=args):
                    result = subprocess.run(prefix + args, cwd=ROOT, capture_output=True, text=True)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(reason, result.stderr)
                    self.assertNotIn("[qemu_test] launch:", result.stderr)
                    self.assertNotIn("[qemu_test] building ISO", result.stderr)

    def test_runner_drains_only_after_clean_exit_and_before_local_stop(self):
        for exit_code, remote_eof in ((0, True), (0, False), (-9, True)):
            with self.subTest(exit=exit_code, eof=remote_eof), tempfile.TemporaryDirectory() as work:
                iso = Path(work) / "fake.iso"
                iso.touch()
                args = SimpleNamespace(
                    workdir=work, markers_file=str(MARKERS), require_marker=[], forbid_marker=[],
                    config=qemu_test.DEFAULT_CONFIG, build=False, build_disk=False, disk=None, iso=str(iso),
                    initrd_overlay=None, cmd=[], scratch_disk=None, scratch_bus="ahci",
                    uefi=False, qemu_arg=[], accel="tcg", mem="512M", interactive=False, timeout=100,
                    boot_timeout=5, ready_marker=qemu_test.DEFAULT_READY_MARKER, post_boot_delay=0,
                    cmd_timeout=5, settle=0, linger=0, screenshot=None, variant=None, image_profile="full",
                )
                order = []
                process = Mock(returncode=None)
                process.poll.side_effect = lambda: process.returncode

                def finish(timeout):
                    if process.returncode is None:
                        order.append("wait-process")
                        process.returncode = exit_code
                    return exit_code

                def drain(timeout):
                    self.assertEqual(timeout, 2.0)
                    self.assertEqual(process.returncode, 0)
                    order.append("drain")
                    return remote_eof

                process.wait.side_effect = finish
                serial = Mock(text=qualified_log())
                serial.wait_for_marker.return_value = True
                peer = Mock(endpoint="127.0.0.1:32100")
                peer.wait_complete.return_value = True
                peer.wait_drained.side_effect = drain
                peer.stop.side_effect = lambda: order.append("stop") or {"ok": True}
                with (patch("net_dhcp_dns_handoff.DhcpDnsPeer", return_value=peer),
                      patch.object(qemu_test, "SerialTail", return_value=serial),
                      patch.object(qemu_test, "Qmp") as qmp,
                      patch.object(qemu_test.subprocess, "Popen", return_value=process),
                      patch.object(qemu_test, "build_qemu_command", return_value=["fake-qemu"]),
                      patch.object(qemu_test, "run_command_actions")):
                    qmp.return_value.quit.side_effect = lambda: order.append("quit")
                    result = qemu_test.run(args)
                self.assertEqual(result.ok, exit_code == 0 and remote_eof, result.reason)
                expected = ["quit", "wait-process", "drain", "stop"] if exit_code == 0 else [
                    "quit", "wait-process", "stop",
                ]
                self.assertEqual(order, expected)
                if result.ok:
                    self.assertEqual(result.network_test["guest_pid"], 41)


if __name__ == "__main__":
    unittest.main()
