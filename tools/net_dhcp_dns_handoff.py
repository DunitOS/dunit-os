"""Opt-in DHCP/DNS qualification on a single localhost E1000 test peer."""
from __future__ import annotations

import re
import struct
from threading import Event
from time import monotonic

from net_dhcp_transport import (
    ACK, ARP, ARP_HEADER, BROADCAST_MAC, DNS, FIRST, IPV4, NAK, REQUEST, SECOND,
    SERVER, ZERO, NetDhcpPeer, ethernet, ipv4, parse_ipv4, parse_request, pseudo, reply,
)
from net_live_transport import dns_answer
from net_test_transport import GUEST_MAC, HOST_MAC, checksum

DNS_B = bytes((192, 0, 2, 54))
QUESTION = b"\x07handoff\x04test\0\0\x01\0\x01"
PENDING = b"\x07pending" + QUESTION
TTL = 180
BOOT = "[INIT] start: PID 1 userspace service manager"
RENEW = "[NETD] DHCP renewed 192.0.2.2"
WITHDRAWN = "[NET-DHCP-DNS] withdrawn: no IPv4, route or DNS; lookup EPIPE"
REAPED = "[INIT] net-acceptance-test: exited cleanly (code 0)"
SERIAL = (
    BOOT, "[NETD] DHCP bound 192.0.2.2",
    "[NET-DHCP-DNS] A: 192.0.2.2 DNS 192.0.2.53 answer 192.0.2.70",
    RENEW, "[NET-DHCP-DNS] unchanged renewal: cached 192.0.2.70",
    RENEW, "[NET-DHCP-DNS] pending A retired: EAGAIN",
    "[NET-DHCP-DNS] B: 192.0.2.2 DNS 192.0.2.54 answer 192.0.2.71",
    "[NETD] DHCP lease removed", WITHDRAWN, "[NETD] DHCP bound 192.0.2.3",
    "[NET-DHCP-DNS] B: 192.0.2.3 DNS 192.0.2.54 answer 192.0.2.71",
    "[NET-DHCP-DNS] complete", REAPED,
)
STAGES = (
    "lease_a", "fresh_a", "unchanged_renewal", "cached_a_no_wire",
    "held_old_a", "renewal_changes_dns_to_b", "fresh_b_same_address",
    "withdrawn_no_query", "replacement_lease_b", "fresh_b_new_address", "final_icmp",
)
STDOUT = "[STDOUT] "
LINK_LOCAL = bytes.fromhex("fe80000000000000505400fffe123456")
ALL_ROUTERS = bytes.fromhex("ff020000000000000000000000000002")
SOLICITED_NODE = bytes.fromhex("ff0200000000000000000001ff123456")
MAX_CLOSING = 32
LEASE_A_READY = (10, b"handoff-lease-a-ready")
LEASE_B_READY = (11, b"handoff-lease-b-ready")


def verify_serial(serial: str) -> int:
    lines = serial.splitlines()
    markers = set(SERIAL)
    ordered = []
    position = {}
    launches, exits, waits = [], [], []
    for index, line in enumerate(lines):
        if line.startswith(STDOUT):
            value = line[len(STDOUT):]
            if value in markers or value.startswith("[NET-DHCP-DNS]"):
                ordered.append(value)
                position[value] = index
            match = re.fullmatch(r"\[INIT\] net-acceptance-test: spawn pid=([1-9][0-9]*)", value)
            if match:
                launches.append((index, match[1]))
        match = re.fullmatch(r"\[PROCESS-RUN\] exited pid=([0-9]+) code=(-?[0-9]+)", line)
        if match:
            exits.append((index, *match.groups()))
        match = re.fullmatch(r"\[WAIT\] pid=([0-9]+) kind=([0-9]+) code=(-?[0-9]+)", line)
        if match:
            waits.append((index, *match.groups()))
    if tuple(ordered) != SERIAL:
        raise ValueError(f"DHCP/DNS guest witness missing, duplicate or out of order: {ordered!r}")
    if len(launches) != 1:
        raise ValueError("DHCP/DNS guest fixture requires exactly one supervised PID")
    launched, pid = launches[0]
    exited = [(index, code) for index, owner, code in exits if owner == pid]
    waited = [(index, kind, code) for index, owner, kind, code in waits if owner == pid]
    if ([code for _, code in exited] != ["0"]
            or [(kind, code) for _, kind, code in waited] != [("0", "0")]
            or not position[BOOT] < launched < position[SERIAL[2]] < position[SERIAL[-2]]
            < exited[0][0] < waited[0][0] < position[REAPED]):
        raise ValueError("DHCP/DNS fixture PID did not exit and reap once with code 0 in order")
    return int(pid)


def harmless_control(frame: bytes) -> str | None:
    """Only this exact NIC's ordinary link-local RS and DAD; never IPv6 DNS."""
    if len(frame) < 62 or frame[6:14] != GUEST_MAC + b"\x86\xdd":
        return None
    size, proto, hops = struct.unpack_from("!HBB", frame, 18)
    src, dst = frame[22:38], frame[38:54]
    if (frame[14] >> 4 != 6 or proto != 58 or hops != 255 or not 8 <= size <= len(frame) - 54
            or frame[:6] != b"\x33\x33" + dst[-4:]):
        return None
    body = frame[54:54 + size]
    if body[1] or checksum(src + dst + struct.pack("!II", size, 58) + body):
        return None
    if (src == LINK_LOCAL and dst == ALL_ROUTERS and body[0] == 133
            and body[4:8] == bytes(4)
            and body[8:] in (b"", b"\x01\x01" + GUEST_MAC)):
        return "ipv6-router-solicitation"
    if (src == bytes(16) and dst == SOLICITED_NODE and body[0] == 135
            and body[4:] == bytes(4) + LINK_LOCAL):
        return "ipv6-link-local-dad"
    return None


def wait_withdrawn(path, stopped, timeout=8.0) -> bool:
    deadline = monotonic() + timeout
    expected = re.compile(rb"(?m)^" + re.escape((STDOUT + WITHDRAWN).encode()) + rb"\r?\n")
    while monotonic() < deadline and not stopped.is_set():
        try:
            with path.open("rb") as serial:
                serial.seek(max(0, serial.seek(0, 2) - 128 * 1024))
                if expected.search(serial.read(128 * 1024)):
                    return True
        except FileNotFoundError:
            pass
        stopped.wait(0.025)
    return False


class DhcpDnsPeer(NetDhcpPeer):
    def __init__(self, workdir, serial):
        super().__init__(workdir)
        self._serial = serial
        self._done = Event()
        self._eof = Event()
        self._closing: list[str] = []
        self._queries: list[dict] = []
        self._lease_readiness: list[dict] = []

    def _receive(self, connection):
        for _ in range(32):
            frame = super()._receive(connection)
            if harmless_control(frame) is None:
                return frame
        raise ValueError("unrelated link-local control budget exceeded")

    @staticmethod
    def _arp_request_from_guest(guest, target):
        return (BROADCAST_MAC + GUEST_MAC + ARP + ARP_HEADER + b"\0\x01"
                + GUEST_MAC + guest + bytes(6) + target).ljust(60, b"\0")

    def _reply_arp(self, connection, guest, host):
        self._send(connection, ethernet(
            GUEST_MAC, ARP, ARP_HEADER + b"\0\x02" + HOST_MAC + host + GUEST_MAC + guest,
        ))

    def _next(self, connection, guest):
        for _ in range(16):
            frame = self._receive(connection)
            if frame[12:14] != ARP:
                return frame
            for host in (SERVER, DNS, DNS_B):
                if frame == self._arp_request_from_guest(guest, host):
                    self._reply_arp(connection, guest, host)
                    break
            else:
                raise ValueError("unexpected ARP in DHCP/DNS test")
        raise ValueError("ARP budget exceeded")

    def _activate_lease(self, connection, address, sequence, witness):
        self._expect_acd(connection, address, ZERO)
        self._send(connection, self._arp_request(address))
        for _ in range(2):
            self._expect_acd(connection, address, ZERO)
        self._expect_acd(connection, address, address)

        # The first announcement already activates the IPv4 lease. Wait for
        # only the second matching announcement and this scoped ready request,
        # in either order; permit at most two ARPs for its fixed DHCP/ICMP peer.
        announcement = self._arp_request_from_guest(address, address)
        peer_arp = self._arp_request_from_guest(address, SERVER)
        announced = False
        arp_count = 0
        echo = None
        order = None
        for _ in range(4):
            frame = self._receive(connection)
            if frame == announcement and not announced:
                self._acd_announcements += 1
                announced = True
            elif frame == peer_arp and arp_count < 2:
                arp_count += 1
                self._reply_arp(connection, address, SERVER)
            elif (len(frame) >= 34 and frame[12:14] == IPV4 and frame[23] == 1
                  and echo is None):
                echo = self._echo(frame, address, sequence, witness)
                order = "announcement-then-ready" if announced else "ready-then-announcement"
            else:
                raise ValueError("unexpected frame while waiting for lease readiness")
            if announced and echo is not None:
                self._send(connection, echo)
                self._lease_readiness.append({
                    "client": ".".join(map(str, address)), "icmp_sequence": sequence,
                    "announcements": 2, "order": order,
                })
                return
        raise ValueError("lease readiness missing second announcement or scoped ICMP")

    def _renew(self, frame):
        request = parse_request(frame, REQUEST, FIRST, SERVER)
        if 50 in request.options or 54 in request.options or 6 not in request.options.get(55, b""):
            raise ValueError("expected regular DHCP renewal requesting DNS")
        return request.xid

    def _echo(self, frame, guest, sequence, witness):
        source, target, request = parse_ipv4(frame, 1)
        if (frame[:6] != HOST_MAC or (source, target) != (guest, SERVER)
                or len(request) != 8 + len(witness) or request[:2] != b"\x08\0"
                or checksum(request) or int.from_bytes(request[6:8], "big") != sequence
                or request[8:] != witness):
            raise ValueError("unexpected scoped ICMP barrier")
        data = bytes(4) + request[4:]
        data = data[:2] + struct.pack("!H", checksum(data)) + data[4:]
        return ethernet(GUEST_MAC, IPV4, ipv4(1, SERVER, guest, data))

    def _renew_and_barrier(self, connection, seq, witness):
        xid = echo = None
        for _ in range(2):
            frame = self._next(connection, FIRST)
            if len(frame) >= 34 and frame[23] == 17 and xid is None:
                xid = self._renew(frame)
            elif len(frame) >= 34 and frame[23] == 1 and echo is None:
                echo = self._echo(frame, FIRST, seq, witness)
            else:
                raise ValueError("unexpected frame while waiting for renewal and ICMP")
        if xid is None or echo is None:
            raise ValueError("incomplete renewal/ICMP barrier")
        return xid, echo

    def _query(self, connection, guest, server, held=False):
        frame = self._next(connection, guest)
        src, dst, payload = parse_ipv4(frame, 17)
        if (src, dst) != (guest, server) or frame[:6] != HOST_MAC or len(payload) < 20:
            raise ValueError("unexpected DNS wire source or destination")
        sport, port, size, check = struct.unpack_from("!4H", payload)
        query = payload[8:]
        question = PENDING if held else QUESTION
        if (not sport or port != 53 or size != len(payload) or not check
                or checksum(pseudo(src, dst, size) + payload)
                or query[2:12] != struct.pack("!5H", 0x0100, 1, 0, 0, 0)
                or query[12:] != question):
            raise ValueError("unexpected DNS wire question")
        octet = 70 if server == DNS else 71
        self._queries.append({"client": ".".join(map(str, guest)),
                              "server": ".".join(map(str, server)),
                              "name": "pending.handoff.test" if held else "handoff.test",
                              "answer": None if held else f"192.0.2.{octet}"})
        if held:
            return
        response = bytearray(dns_answer(query, QUESTION, octet, False))
        struct.pack_into("!I", response, len(response) - 10, TTL)
        wire = struct.pack("!4H", 53, sport, 8 + len(response), 0) + response
        check = checksum(pseudo(server, guest, len(wire)) + wire) or 0xffff
        wire = wire[:6] + struct.pack("!H", check) + wire[8:]
        self._send(connection, ethernet(GUEST_MAC, IPV4, ipv4(17, server, guest, wire)))

    def _serve(self, conn):
        self._discover(conn)
        if not self._settle_initial_link():
            return
        self._select(conn, self._discover(conn), FIRST, dns=DNS)
        self._activate_lease(conn, FIRST, *LEASE_A_READY)
        self._stages.append("lease_a")
        self._query(conn, FIRST, DNS)
        self._stages.append("fresh_a")

        xid, echo = self._renew_and_barrier(conn, 1, b"handoff-renewed")
        self._send(conn, reply(ACK, xid, FIRST, unicast=True, dns=DNS))
        self._stages.append("unchanged_renewal")
        self._send(conn, echo)
        xid, echo = self._renew_and_barrier(conn, 2, b"handoff-change")
        self._stages.append("cached_a_no_wire")
        self._send(conn, echo)
        self._query(conn, FIRST, DNS, held=True)
        self._stages.append("held_old_a")
        self._send(conn, reply(ACK, xid, FIRST, unicast=True, dns=DNS_B))
        self._stages.append("renewal_changes_dns_to_b")
        self._query(conn, FIRST, DNS_B)
        self._stages.append("fresh_b_same_address")

        xid = self._renew(self._next(conn, FIRST))
        self._send(conn, reply(NAK, xid, ZERO))
        if not wait_withdrawn(self._serial, self._stop):
            raise ValueError("missing actual guest withdrawal receipt")
        discover = self._discover(conn)  # Reject any DNS traffic before the new lease.
        self._stages.append("withdrawn_no_query")
        self._select(conn, discover, SECOND, dns=DNS_B)
        self._activate_lease(conn, SECOND, *LEASE_B_READY)
        self._stages.append("replacement_lease_b")
        self._query(conn, SECOND, DNS_B)
        self._stages.append("fresh_b_new_address")
        self._send(conn, self._echo(self._next(conn, SECOND), SECOND, 3, b"handoff-complete"))
        self._stages.append("final_icmp")

    def _exchange(self, connection):
        try:
            self._serve(connection)
        finally:
            self._done.set()
        if tuple(self._stages) == STAGES:
            self._drain(connection)

    def _drain(self, connection):
        while not self._stop.is_set():
            prefix = self._read(connection, 4)
            if prefix is None:
                if not self._stop.is_set():
                    self._eof.set()
                return
            size, = struct.unpack("!I", prefix)
            if not 60 <= size <= 1514:
                raise ValueError("invalid closing Ethernet length")
            frame = self._read(connection, size)
            if frame is None:
                raise ValueError("truncated closing Ethernet frame")
            self._packets += 1
            self._bytes += size
            kind = harmless_control(frame)
            if kind is None:
                raise ValueError("unexpected wire traffic after final ICMP")
            if len(self._closing) >= MAX_CLOSING:
                raise ValueError("closing Ethernet frame budget exceeded")
            self._closing.append(kind)

    def wait_complete(self, timeout):
        return self._done.wait(timeout) and tuple(self._stages) == STAGES

    def wait_drained(self, timeout):
        return self._eof.wait(timeout)

    def _finish_exchange(self):
        if tuple(self._stages) != STAGES:
            self.errors.append(f"incomplete DHCP/DNS stages: {self._stages!r}")
        if not self._eof.is_set():
            self.errors.append("no clean remote EOF")
        if (self._acd_probes, self._acd_announcements, len(self._lease_readiness)) != (6, 4, 2):
            self.errors.append("missing exact probes, announcements or app readiness barriers")
        return {"handoff_stages": self._stages, "dns_transactions": self._queries,
                "acd_probes": self._acd_probes, "acd_announcements": self._acd_announcements,
                "lease_readiness": self._lease_readiness,
                "dns_answer_ttl_seconds": TTL, "remote_eof": self._eof.is_set(),
                "closing_ethernet": self._closing}
