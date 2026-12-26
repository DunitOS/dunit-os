#!/usr/bin/env python3
"""Host-only normal local peer wire contract check."""
from pathlib import Path
import socket
import tempfile
import unittest

from net_dhcp_transport import ARP, BROADCAST_MAC
from net_live_transport import ACK, FIN, PSH, SYN, advance
from net_resource_graph_transport import HOST_SEQUENCE, STAGES, ResourceGraphSocketPeer
from net_socket_transport import GUEST, HOST, TCP_LENGTH, TCP_REPLY, UDP_REPLY, host_tcp, host_udp
from net_static_transport import arp, ethernet
from net_test_transport import GUEST_MAC, HOST_MAC
from test_net_socket_transport import guest_tcp, guest_udp, receive, send


class ResourceGraphPeerTests(unittest.TestCase):
    def test_normal_local_udp_and_ordered_tcp_fin(self):
        with tempfile.TemporaryDirectory() as workdir:
            peer = ResourceGraphSocketPeer(Path(workdir))
            peer.start()
            try:
                host, port = peer.endpoint.split(":")
                with socket.create_connection((host, int(port)), timeout=3) as connection:
                    for address in [bytes(4)] * 3 + [GUEST] * 2:
                        send(connection, ethernet(BROADCAST_MAC, GUEST_MAC, ARP,
                                                  arp(1, GUEST_MAC, address, bytes(6), GUEST)))
                    send(connection, ethernet(BROADCAST_MAC, GUEST_MAC, ARP,
                                              arp(1, GUEST_MAC, GUEST, bytes(6), HOST)))
                    self.assertEqual(receive(connection), ethernet(
                        GUEST_MAC, HOST_MAC, ARP, arp(2, HOST_MAC, HOST, GUEST_MAC, GUEST)))
                    send(connection, guest_udp())
                    self.assertEqual(receive(connection), host_udp(49222, UDP_REPLY))
                    guest_seq = 700
                    send(connection, guest_tcp(guest_seq, 0, SYN))
                    guest_seq = advance(guest_seq, 1)
                    host_seq = advance(HOST_SEQUENCE, 1)
                    self.assertEqual(receive(connection), host_tcp(49223, HOST_SEQUENCE, guest_seq, SYN | ACK))
                    send(connection, guest_tcp(guest_seq, host_seq, ACK))
                    for offset in range(0, TCP_LENGTH, 1000):
                        data = bytes(i % 251 for i in range(offset, min(TCP_LENGTH, offset + 1000)))
                        send(connection, guest_tcp(guest_seq, host_seq, ACK | PSH, data))
                        guest_seq = advance(guest_seq, len(data))
                        self.assertEqual(receive(connection), host_tcp(49223, host_seq, guest_seq, ACK))
                    self.assertEqual(receive(connection), host_tcp(49223, host_seq, guest_seq, ACK | PSH, TCP_REPLY))
                    host_seq = advance(host_seq, len(TCP_REPLY))
                    self.assertEqual(receive(connection), host_tcp(49223, host_seq, guest_seq, ACK | FIN))
                    host_seq = advance(host_seq, 1)
                    send(connection, guest_tcp(guest_seq, host_seq, ACK | FIN))
                    self.assertEqual(receive(connection), host_tcp(49223, host_seq, advance(guest_seq, 1), ACK))
                    self.assertTrue(peer.wait_complete(3))
                result = peer.stop()
                self.assertTrue(result["ok"], result)
                self.assertEqual(tuple(result["socket_stages"]), STAGES)
            finally:
                peer.stop()


if __name__ == "__main__":
    unittest.main()
