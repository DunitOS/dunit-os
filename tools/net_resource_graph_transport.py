"""Bounded normal UDP/TCP wire exchange for the native SDK Resource Graph.

Uses the existing isolated localhost QEMU Ethernet transport. No host NIC,
Internet, external address, injected fault or altered application policy.
"""
from __future__ import annotations

from net_dhcp_transport import ARP, BROADCAST_MAC
from net_live_transport import ACK, FIN, PSH, SYN, advance
from net_socket_transport import (GUEST, HOST, TCP_LENGTH, TCP_REPLY, UDP_REPLY,
                                  NetSocketPeer, check_udp, host_tcp, host_udp, parse_tcp)
from net_static_transport import arp, ethernet
from net_test_transport import GUEST_MAC

STAGES = ("udp_datagram", "tcp_connected", "tcp_stream", "tcp_fin")
HOST_SEQUENCE = 0x50900000


class ResourceGraphSocketPeer(NetSocketPeer):
    """Verify actual ordinary Ethernet frames, checksums, bytes and TCP FIN."""

    def wait_complete(self, timeout: float) -> bool:
        return self._done.wait(timeout) and tuple(self._stages) == STAGES

    def _wire(self, connection) -> None:
        endpoint = check_udp(self._next_ipv4(connection))
        self._send(connection, host_udp(endpoint, UDP_REPLY))
        self._stages.append("udp_datagram")

        endpoint, sequence, ack, flags, data = parse_tcp(self._next_ipv4(connection))
        if (ack, flags, data) != (0, SYN, b""):
            raise ValueError("expected ordinary TCP SYN")
        guest_start = advance(sequence, 1)
        guest_next = guest_start
        host_next = advance(HOST_SEQUENCE, 1)
        self._send(connection, host_tcp(endpoint, HOST_SEQUENCE, guest_next, SYN | ACK))

        # Accept the handshake ACK alone or combined with the first data. Verify
        # every byte at its sequence position and acknowledge only received data.
        for _ in range(128):
            source, sequence, ack, flags, data = parse_tcp(self._next_ipv4(connection))
            if source != endpoint or ack != host_next or flags not in (ACK, ACK | PSH):
                raise ValueError("unexpected normal TCP transfer frame")
            if "tcp_connected" not in self._stages:
                self._stages.append("tcp_connected")
            if not data:
                continue
            offset = (sequence - guest_start) & 0xffffffff
            end = offset + len(data)
            if end > TCP_LENGTH or data != bytes(i % 251 for i in range(offset, end)):
                raise ValueError("ordinary TCP bytes or sequence mismatch")
            if offset <= self._tcp_received < end:
                self._tcp_received = end
                guest_next = advance(guest_start, end)
            # Duplicate/out-of-order frames receive the current cumulative ACK;
            # the fixture never advances across missing stream bytes.
            self._send(connection, host_tcp(endpoint, host_next, guest_next, ACK))
            if self._tcp_received == TCP_LENGTH:
                break
        else:
            raise ValueError("ordinary TCP request incomplete")
        self._stages.append("tcp_stream")

        # Send ordinary data, then an orderly FIN. The real SDK must drain the
        # response, observe EOF, and shut down its write side before local close.
        reply_start = host_next
        self._send(connection, host_tcp(endpoint, host_next, guest_next, ACK | PSH, TCP_REPLY))
        host_next = advance(host_next, len(TCP_REPLY))
        reply_end = host_next
        self._send(connection, host_tcp(endpoint, host_next, guest_next, ACK | FIN))
        host_next = advance(host_next, 1)
        for _ in range(24):
            source, sequence, ack, flags, data = parse_tcp(self._next_ipv4(connection))
            if (source != endpoint or sequence != guest_next or data or
                    ack not in (reply_start, reply_end, host_next) or flags not in (ACK, ACK | FIN)):
                raise ValueError("unexpected ordinary TCP close frame")
            if flags == ACK | FIN:
                if ack != host_next:
                    raise ValueError("guest write shutdown did not acknowledge peer EOF")
                self._send(connection, host_tcp(endpoint, host_next, advance(guest_next, 1), ACK))
                self._stages.append("tcp_fin")
                break
        else:
            raise ValueError("ordinary TCP FIN missing")

        # Preserve the existing static address bring-up completion without
        # injecting any address conflict or testing a revocation policy.
        if self._announcements == 1:
            second = ethernet(BROADCAST_MAC, GUEST_MAC, ARP,
                              arp(1, GUEST_MAC, GUEST, bytes(6), GUEST))
            if self._receive(connection) != second:
                raise ValueError("missing second static announcement")
            self._announcements += 1

    def _finish_exchange(self) -> dict:
        if tuple(self._stages) != STAGES or self._announcements != 2 or self._tcp_received != TCP_LENGTH:
            self.errors.append(f"incomplete Resource Graph exchange: {self._stages!r}")
        return {"protocols": ["ARP", "UDP", "TCP"], "socket_stages": self._stages,
                "tcp_bytes": self._tcp_received, "udp_reply_bytes": len(UDP_REPLY),
                "static_probes": self._probes, "static_announcements": self._announcements,
                "wire_fin_acknowledged": "tcp_fin" in self._stages}
