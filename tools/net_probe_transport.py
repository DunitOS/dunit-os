"""Local-only QEMU peer for the single-endpoint dnet probe diagnostic.

Uses the existing isolated Ethernet/DNS/TCP fixture helpers, fixed documentation
addresses, and one known service endpoint. No host routing, external DNS or
arbitrary destination selection.
"""
from threading import Event

from net_dhcp_transport import ARP, BROADCAST_MAC, IPV4
from net_dns_transport import GUEST, PRIMARY_DNS, TARGET_HOST, DNS_PORT
from net_dns_transport import host_udp, host_tcp, parse_udp, parse_tcp, nxdomain_soa
from net_live_transport import ACK, FIN, SYN, advance, dns_answer
from net_static_transport import arp, ethernet
from net_test_transport import EthernetPeer, GUEST_MAC, HOST_MAC

PORT = 5432
Q_NAME = b"\x05probe\x02du\x03net\x04test\x00\x00\x01\x00\x01"
Q_MISSING = b"\x07missing" + Q_NAME
STAGES = ["dns_answer", "tcp_connected_ack", "dns_nxdomain", "single_timeout_syn"]


class NetProbePeer(EthernetPeer):
    def __init__(self, workdir):
        super().__init__(workdir)
        self._done = Event()
        self.stages = []
        self.probes = self.announcements = 0
        self.connected_port = self.timeout_port = None
        self.guest_next = None
        self.host_next = 0x60700001

    def wait_complete(self, timeout):
        return self._done.wait(timeout) and self.stages == STAGES

    def _exchange(self, connection):
        try:
            self._serve(connection)
        finally:
            self._done.set()
        # Preserve carrier throughout the guest deadline; no response to the
        # designated second connection and no network outside this local peer.
        self._stop.wait()

    def _serve(self, connection):
        for _ in range(80):
            frame = self._receive(connection)
            if frame[12:14] == ARP:
                if frame == ethernet(BROADCAST_MAC, GUEST_MAC, ARP, arp(1, GUEST_MAC, bytes(4), bytes(6), GUEST)):
                    self.probes += 1
                    if self.probes > 3 or self.announcements:
                        raise ValueError("unexpected address probe sequence")
                elif frame == ethernet(BROADCAST_MAC, GUEST_MAC, ARP, arp(1, GUEST_MAC, GUEST, bytes(6), GUEST)):
                    self.announcements += 1
                    if self.probes != 3 or self.announcements > 2:
                        raise ValueError("unexpected static address announcement")
                else:
                    for target in (PRIMARY_DNS, TARGET_HOST):
                        if frame == ethernet(BROADCAST_MAC, GUEST_MAC, ARP, arp(1, GUEST_MAC, GUEST, bytes(6), target)):
                            self._send(connection, ethernet(GUEST_MAC, HOST_MAC, ARP,
                                                           arp(2, HOST_MAC, target, GUEST_MAC, GUEST)))
                            break
                    else:
                        raise ValueError("unexpected ARP target in the isolated probe fixture")
                continue
            if frame[12:14] != IPV4:
                continue
            if self.probes != 3 or not self.announcements:
                raise ValueError("probe transmitted before static IPv4 ownership")
            if frame[23] == 17:
                dst, sport, dport, packet = parse_udp(frame)
                if dst != PRIMARY_DNS or dport != DNS_PORT:
                    raise ValueError("probe queried a different DNS endpoint")
                if packet[12:] == Q_NAME and not self.stages:
                    self._send(connection, host_udp(PRIMARY_DNS, DNS_PORT, sport, dns_answer(packet, Q_NAME, 10, False)))
                    self.stages.append(STAGES[0])
                elif packet[12:] == Q_MISSING and self.stages == STAGES[:2]:
                    self._send(connection, host_udp(PRIMARY_DNS, DNS_PORT, sport, nxdomain_soa(packet, Q_MISSING)))
                    self.stages.append(STAGES[2])
                else:
                    raise ValueError("unexpected or repeated DNS query from single endpoint fixture")
                continue
            if frame[23] != 6:
                raise ValueError("unexpected IPv4 protocol in TCP-only fixture")
            dst, sport, dport, seq, ack, flags, data = parse_tcp(frame)
            if dst != TARGET_HOST or dport != PORT or data:
                raise ValueError("unexpected TCP endpoint or application payload")
            if self.connected_port is None and self.stages == STAGES[:1] and flags == SYN and ack == 0:
                self.connected_port = sport
                self.guest_next = advance(seq, 1)
                self._send(connection, host_tcp(TARGET_HOST, PORT, sport, self.host_next - 1, self.guest_next, SYN | ACK))
                continue
            if sport == self.connected_port:
                if self.stages == STAGES[:1] and (seq, ack, flags) == (self.guest_next, self.host_next, ACK):
                    self.stages.append(STAGES[1])
                elif flags & FIN:
                    self._send(connection, host_tcp(TARGET_HOST, PORT, sport, self.host_next, advance(seq, 1), ACK))
                elif flags & 0x04 or flags == ACK:
                    # Ordinary close or final acknowledgment of the one opened socket.
                    pass
                else:
                    raise ValueError("unexpected connected probe stream flags")
                continue
            if self.stages == STAGES[:3] and flags == SYN and ack == 0:
                self.timeout_port = sport
                self.stages.append(STAGES[3])
                return
            raise ValueError("unexpected new connection in single endpoint diagnostic")
        raise ValueError("probe fixture exceeded bounded frame count")

    def _finish_exchange(self):
        if self.stages != STAGES or self.connected_port == self.timeout_port:
            self.errors.append("incomplete DNS/TCP operator diagnostic exchange")
        return {"stages": self.stages, "static_arp_probes": self.probes,
                "static_announcements": self.announcements,
                "connected_source_port": self.connected_port, "timeout_source_port": self.timeout_port,
                "service_endpoint": "192.0.2.10:5432", "application_payload_bytes": 0}
