"""Normal wire-state host oracle; actual carrier changes are native QEMU only."""
import struct
import tempfile
import unittest
from pathlib import Path
from net_link_recovery_transport import NetLinkRecoveryPeer,NAME,payload
from net_dhcp_transport import ARP,BROADCAST_MAC
from net_live_transport import ACK,FIN,PSH,SYN,advance
from net_socket_transport import GUEST,HOST,UDP_PORT
from net_static_transport import arp,ethernet
from net_test_transport import GUEST_MAC
from test_net_reliability_transport import guest_tcp,guest_udp,host_tcp_fields,host_ipv4_fields


class NormalLinkPeer(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory();self.p=NetLinkRecoveryPeer(Path(self.temp.name));self.sent=[]
        self.p._send=lambda _c,frame:self.sent.append(frame)
    def tearDown(self):self.temp.cleanup()

    def probes(self):
        probe=ethernet(BROADCAST_MAC,GUEST_MAC,ARP,arp(1,GUEST_MAC,bytes(4),bytes(6),GUEST))
        for _ in range(3):self.p._arp(None,probe)
        self.p._arp(None,ethernet(BROADCAST_MAC,GUEST_MAC,ARP,arp(1,GUEST_MAC,GUEST,bytes(6),GUEST)))

    def dns(self,phase):
        q=b"\x12\x34"+struct.pack("!5H",0x0100,1,0,0,0)+NAME+b"\0\1\0\1"
        self.p._udp(None,guest_udp(49160,53,q))
        _,_,answer=host_ipv4_fields(self.sent[-1],17)
        self.assertEqual(answer[-4:],bytes((192,0,2,10+phase)))

    def tcp(self,phase,port,seq):
        p=self.p;p._tcp(None,guest_tcp(port,seq,0,SYN));s=p.stream
        g=advance(seq,1);h=s.host_base
        self.assertEqual(host_tcp_fields(self.sent[-1]),(advance(h,-1),g,SYN|ACK,b""))
        p._tcp(None,guest_tcp(port,g,h,ACK));data=payload(phase+1,64 if phase==0 else 128)
        p._tcp(None,guest_tcp(port,g,h,ACK|PSH,data))
        self.assertEqual(host_tcp_fields(self.sent[-1]),(h,advance(g,len(data)),ACK|PSH,bytes(x^0xa5 for x in data)))
        p._tcp(None,guest_tcp(port,advance(g,len(data)),advance(h,len(data)),ACK))
        return g,h,len(data)

    def udp(self,phase):
        data=payload(phase+1,48 if phase==0 else 96)
        self.p._udp(None,guest_udp(49161+phase,UDP_PORT,data))
        _,_,out=host_ipv4_fields(self.sent[-1],17)
        self.assertEqual(out[8:],bytes(x^0xa5 for x in data))

    def test_normal_carrier_epochs_with_no_peer_fin_on_old_stream(self):
        p=self.p;self.probes();self.dns(0);g,h,n=self.tcp(0,49152,0xfffffff0);self.udp(0)
        # Ordinary duplicate data has no new payload/echo credit or new stream.
        sent=p.stream.echo_sent;p._tcp(None,guest_tcp(49152,g,advance(h,n),ACK|PSH,payload(1,64)))
        self.assertEqual(p.stream.echo_sent,sent);self.assertEqual(p.tcp_duplicate_bytes,64)
        self.assertFalse(p.stream.host_fin);self.assertFalse(p.stream.guest_fin)
        self.probes();self.assertEqual(p.phase,1);self.assertIsNone(p.stream)
        self.assertEqual((p.old['guest_bytes'],p.old['peer_echo_bytes_acked'],p.old['peer_fin']),(64,64,False))
        self.dns(1);g,h,n=self.tcp(1,49153,0x10203040)
        p._tcp(None,guest_tcp(49153,advance(g,n),advance(h,n),ACK|FIN));self.assertEqual(host_tcp_fields(self.sent[-1]),(advance(h,n),advance(g,n+1),ACK|FIN,b""))
        p._tcp(None,guest_tcp(49153,advance(g,n+1),advance(h,n+1),ACK));self.udp(1)
        self.assertTrue(p._completed());self.assertEqual(p.dns_answers,["192.0.2.10","192.0.2.11"]);self.assertEqual(p.fresh['peer_echo_bytes_acked'],128)

if __name__=="__main__":unittest.main()
