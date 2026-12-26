"""Host-only normal-flow checks; the native gates use actual guest and wire."""
import socket
import struct
import tempfile
import unittest
from pathlib import Path
from net_dhcp_transport import IPV4, ipv4, parse_ipv4
from net_live_transport import ACK, FIN, PSH, SYN, advance, pseudo
from net_socket_transport import GUEST, HOST, TCP_PORT, UDP_PORT
from net_static_transport import ethernet
from net_test_transport import GUEST_MAC, HOST_MAC, checksum
from net_reliability_transport import NetReliabilityPeer, NAMES, SILENT_PORT, RTO, data_at


def guest_tcp(sport,seq,ack,flags,data=b"",win=16384):
    p=struct.pack("!HHIIBBHHH",sport,TCP_PORT,seq,ack,0x50,flags,win,0,0)+data
    chk=checksum(pseudo(GUEST,HOST,6,len(p))+p)
    return ethernet(HOST_MAC,GUEST_MAC,IPV4,ipv4(6,GUEST,HOST,p[:16]+struct.pack("!H",chk)+p[18:]))


def guest_udp(sport,dport,data):
    n=len(data)+8;p=struct.pack("!HHHH",sport,dport,n,0)+data
    chk=checksum(pseudo(GUEST,HOST,17,n)+p) or 0xffff
    return ethernet(HOST_MAC,GUEST_MAC,IPV4,ipv4(17,GUEST,HOST,p[:6]+struct.pack("!H",chk)+p[8:]))


def host_ipv4_fields(frame,protocol):
    assert frame[:14]==GUEST_MAC+HOST_MAC+IPV4
    h=frame[14:34];total=int.from_bytes(h[2:4],"big")
    assert h[0]==0x45 and h[9]==protocol and checksum(h)==0 and h[12:20]==HOST+GUEST and 20<=total<=len(frame)-14
    return HOST,GUEST,frame[34:14+total]


def host_tcp_fields(frame):
    src,dst,p=host_ipv4_fields(frame,6)
    assert (src,dst)==(HOST,GUEST) and checksum(pseudo(HOST,GUEST,6,len(p))+p)==0
    _,_,seq,ack,off,flags,_,_,_=struct.unpack("!HHIIBBHHH",p[:20]);return seq,ack,flags,p[(off>>4)*4:]


class NormalPeerTests(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory();self.p=NetReliabilityPeer(Path(self.tmp.name));self.sent=[]
        self.p._send=lambda _c,frame:self.sent.append(frame)
    def tearDown(self):self.tmp.cleanup()

    def start_short(self,win=16384):
        p=self.p;p.records=[{},{}];p.dns_names.add(2);p.udp_rounds.add(2);p.silent=1
        sport=49170;seq=0xfffffff0;g=advance(seq,1)
        p._tcp(None,guest_tcp(sport,seq,0,SYN,win=win));s=p.stream
        self.assertIsNotNone(s);h=s.host_base
        self.assertEqual(host_tcp_fields(self.sent[-1]),(advance(h,-1),g,SYN|ACK,b""))
        p._tcp(None,guest_tcp(sport,g,h,ACK,win=win));return sport,g,h,s

    def test_normal_exact_echo_wrap_and_clean_fin(self):
        sport,g,h,s=self.start_short();p=self.p;payload=data_at(2,0,64)
        p._tcp(None,guest_tcp(sport,g,h,ACK|PSH,payload));self.assertEqual(host_tcp_fields(self.sent[-1]),(h,advance(g,64),ACK|PSH,bytes(x^0xa5 for x in payload)))
        p._tcp(None,guest_tcp(sport,advance(g,64),advance(h,64),ACK|FIN));self.assertEqual(host_tcp_fields(self.sent[-1]),(advance(h,64),advance(g,65),ACK|FIN,b""))
        p._tcp(None,guest_tcp(sport,advance(g,65),advance(h,65),ACK));self.assertIsNone(p.stream)
        self.assertEqual((p.records[-1]["guest_bytes"],p.records[-1]["peer_echo_bytes_acked"]),(64,64))

    def test_normal_backpressure_and_timeout_retransmit(self):
        sport,g,h,s=self.start_short(win=0);p=self.p
        p._tcp(None,guest_tcp(sport,g,h,ACK|PSH,data_at(2,0,64),win=0));self.assertEqual(s.sent,0)
        self.assertEqual(host_tcp_fields(self.sent[-1]),(h,advance(g,64),ACK,b""))
        p._tcp(None,guest_tcp(sport,advance(g,64),h,ACK,win=16));self.assertEqual(s.sent,16)
        expected=self.sent[-1];s.last_progress-=RTO+1;p._retry(None);self.assertEqual(self.sent[-1],expected);self.assertEqual((s.sent,s.retransmissions),(16,1))
        p._tcp(None,guest_tcp(sport,advance(g,64),advance(h,16),ACK,win=64));self.assertEqual(s.sent,64)
        self.assertEqual(host_tcp_fields(self.sent[-1])[3],data_at(2,16,48,echo=True))

    def test_dns_udp_and_one_silent_normal_datagram(self):
        p=self.p;question=NAMES[0]+b"\0\1\0\1";query=b"\x12\x34"+struct.pack("!5H",0x0100,1,0,0,0)+question
        p._udp(None,guest_udp(49152,53,query));self.assertEqual(p.dns_names,{0})
        _,_,reply=host_ipv4_fields(self.sent[-1],17);self.assertEqual(reply[8:10],b"\x12\x34");self.assertEqual(reply[-4:],HOST)
        payload=data_at(0,0,128);p._udp(None,guest_udp(49153,UDP_PORT,payload));self.assertEqual(p.udp_rounds,{0})
        _,_,echo=host_ipv4_fields(self.sent[-1],17);self.assertEqual(echo[8:],bytes(x^0xa5 for x in payload))
        p.records.append({});n=len(self.sent);p._udp(None,guest_udp(49154,SILENT_PORT,b"ordinary-unanswered-datagram"));self.assertEqual((p.silent,len(self.sent)),(1,n))

if __name__=="__main__":unittest.main()
