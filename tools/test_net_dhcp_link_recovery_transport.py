"""Host normal-protocol oracle. Actual carrier events are native QEMU only."""
import struct
import tempfile
import unittest
from pathlib import Path
from net_dhcp_transport import (ACK as DHCP_ACK, ARP, BROADCAST, BROADCAST_MAC,
    CLASSLESS_ROUTE, COOKIE, DISCOVER, IPV4, MASK, OFFER, ON_LINK_ROUTE,
    REQUEST, SERVER, ZERO, ipv4, option, options, pseudo as dhcp_pseudo)
from net_dhcp_link_recovery_transport import NetDhcpLinkRecoveryPeer
from net_link_recovery_transport import NAME, payload
from net_live_transport import ACK, FIN, PSH, SYN, advance, pseudo
from net_socket_transport import HOST, TCP_PORT, UDP_PORT
from net_static_transport import arp, ethernet
from net_test_transport import GUEST_MAC, HOST_MAC, checksum


def discover_or_request(kind, xid, address=None):
    body = bytearray(240)
    body[:4] = b"\1\1\6\0"
    struct.pack_into("!I",body,4,xid)
    body[28:34] = GUEST_MAC
    body[236:240] = COOKIE
    body += option(53,bytes((kind,))) + option(55,bytes((1,121,3,6)))
    if address is not None:
        body += option(50,address) + option(54,SERVER)
    body += b"\xff"
    body = body.ljust(300,b"\0")
    length = 8+len(body)
    udp=struct.pack("!4H",68,67,length,0)+body
    c=checksum(dhcp_pseudo(ZERO,BROADCAST,length)+udp) or 0xffff
    return ethernet(BROADCAST_MAC,GUEST_MAC,IPV4,ipv4(17,ZERO,BROADCAST,udp[:6]+struct.pack("!H",c)+udp[8:]))


def reply_fields(frame, src, dst, proto):
    assert frame[6:14] == HOST_MAC+IPV4
    h=frame[14:34]
    n=int.from_bytes(h[2:4],"big")
    assert h[0]==0x45 and h[9]==proto and h[12:20]==src+dst and checksum(h)==0
    data=frame[34:14+n]
    assert checksum(pseudo(src,dst,proto,len(data))+data)==0
    return data


def guest_udp(src,dst,sport,dport,data):
    n=len(data)+8
    udp=struct.pack("!4H",sport,dport,n,0)+data
    c=checksum(pseudo(src,dst,17,n)+udp) or 0xffff
    return ethernet(HOST_MAC,GUEST_MAC,IPV4,ipv4(17,src,dst,udp[:6]+struct.pack("!H",c)+udp[8:]))


def guest_tcp(src,sport,seq,ack,flags,data=b""):
    tcp=struct.pack("!HHIIBBHHH",sport,TCP_PORT,seq,ack,0x50,flags,4096,0,0)+data
    c=checksum(pseudo(src,HOST,6,len(tcp))+tcp)
    return ethernet(HOST_MAC,GUEST_MAC,IPV4,ipv4(6,src,HOST,tcp[:16]+struct.pack("!H",c)+tcp[18:]))


class NormalDhcpCarrierPeer(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory()
        self.p=NetDhcpLinkRecoveryPeer(Path(self.temp.name))
        self.sent=[]
        self.p._send=lambda _c,frame:self.sent.append(frame)

    def tearDown(self):
        self.temp.cleanup()

    def lease(self,phase,xid):
        p=self.p
        address=p.addresses[phase]
        dns=p.dns_servers[phase]
        p._ipv4(None,discover_or_request(DISCOVER,xid))
        for kind in (OFFER,DHCP_ACK):
            if kind==DHCP_ACK:
                p._ipv4(None,discover_or_request(REQUEST,xid,address))
            frame=self.sent[-1]
            self.assertEqual(frame[:6],BROADCAST_MAC)
            udp=reply_fields(frame,SERVER,BROADCAST,17)
            self.assertEqual(struct.unpack_from("!3H",udp),(67,68,len(udp)))
            body=udp[8:]
            self.assertEqual(struct.unpack_from("!I",body,4)[0],xid)
            self.assertEqual(body[16:20],address)
            self.assertEqual(body[28:34],GUEST_MAC)
            opts=options(body[240:])
            self.assertEqual((opts[53],opts[54],opts[1],opts[6]),(bytes((kind,)),SERVER,MASK,dns))
            self.assertEqual(opts[121],CLASSLESS_ROUTE+(ON_LINK_ROUTE if phase==0 else b""))
            self.assertEqual(tuple(int.from_bytes(opts[k],"big") for k in (51,58,59)),(120,60,105))
        for sender,count in ((ZERO,3),(address,2)):
            frame=ethernet(BROADCAST_MAC,GUEST_MAC,ARP,arp(1,GUEST_MAC,sender,bytes(6),address))
            for _ in range(count):
                p._arp(None,frame)
        for host in (dns,HOST):
            p._arp(None,ethernet(BROADCAST_MAC,GUEST_MAC,ARP,arp(1,GUEST_MAC,address,bytes(6),host)))
            self.assertEqual(self.sent[-1],ethernet(GUEST_MAC,HOST_MAC,ARP,arp(2,HOST_MAC,host,GUEST_MAC,address)))

    def application(self,phase):
        p=self.p;ip=p.addresses[phase];dns=p.dns_servers[phase]
        q=b"\x12\x34"+struct.pack("!5H",0x0100,1,0,0,0)+NAME+b"\0\1\0\1"
        p._ipv4(None,guest_udp(ip,dns,49160,53,q))
        answer=reply_fields(self.sent[-1],dns,ip,17)
        self.assertEqual(answer[-4:],bytes((192,0,2,10+phase)))
        self.assertEqual(struct.unpack_from("!I",answer,len(answer)-10)[0],180)
        data=payload(phase+1,48 if phase==0 else 96)
        p._ipv4(None,guest_udp(ip,HOST,49161,UDP_PORT,data))
        self.assertEqual(reply_fields(self.sent[-1],HOST,ip,17)[8:],bytes(x^0xa5 for x in data))
        sport=49152+phase;seq=0xfffffff0 if phase==0 else 0x10203040
        p._ipv4(None,guest_tcp(ip,sport,seq,0,SYN))
        s=p.stream;g=advance(seq,1);h=s.host_base
        syn=reply_fields(self.sent[-1],HOST,ip,6)
        self.assertEqual(struct.unpack_from("!II",syn,4),(advance(h,-1),g))
        self.assertEqual(syn[13],SYN|ACK)
        p._ipv4(None,guest_tcp(ip,sport,g,h,ACK))
        data=payload(phase+1,64 if phase==0 else 128)
        p._ipv4(None,guest_tcp(ip,sport,g,h,ACK|PSH,data))
        self.assertEqual(reply_fields(self.sent[-1],HOST,ip,6)[20:],bytes(x^0xa5 for x in data))
        g=advance(g,len(data));h=advance(h,len(data))
        p._ipv4(None,guest_tcp(ip,sport,g,h,ACK))
        if phase==1:
            p._ipv4(None,guest_tcp(ip,sport,g,h,ACK|FIN))
            self.assertEqual(reply_fields(self.sent[-1],HOST,ip,6)[13],FIN|ACK)
            p._ipv4(None,guest_tcp(ip,sport,advance(g,1),advance(h,1),ACK))

    def test_two_legitimate_leases_with_new_address_dns_and_stream(self):
        self.lease(0,0x1234)
        self.application(0)
        self.assertFalse(self.p.stream.host_fin)
        self.lease(1,0x5678)
        self.application(1)
        p=self.p
        self.assertTrue(p._completed())
        self.assertEqual(p.errors,[])
        self.assertEqual(p.old["source_ip"],"192.0.2.2")
        self.assertEqual(p.fresh["source_ip"],"192.0.2.3")
        self.assertEqual(p.dns_transactions,[
            {"client":"192.0.2.2","server":"192.0.2.53","answer":"192.0.2.10","ttl_seconds":180},
            {"client":"192.0.2.3","server":"192.0.2.54","answer":"192.0.2.11","ttl_seconds":180}])
        self.assertEqual(p.probes,[3,3])
        self.assertEqual(p.announcements,[2,2])
        self.assertFalse(p.old["peer_fin"])
        self.assertTrue(p.fresh["guest_fin"] and p.fresh["peer_fin"])
        self.assertEqual((p.old["peer_echo_bytes_acked"],p.fresh["peer_echo_bytes_acked"]),(64,128))


if __name__=="__main__":
    unittest.main()
