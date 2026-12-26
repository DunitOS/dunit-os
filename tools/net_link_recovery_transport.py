"""Ordinary isolated IPv4 peer for actual QEMU carrier down/up.

The peer does not send an RST/FIN to force the old stream closed. It observes
it open before carrier loss, then the new real ARP probe sequence, fresh DNS
answer and a separate previously unowned stream after carrier restoration.
"""
from __future__ import annotations
from dataclasses import dataclass
import select
import socket
import threading
import time
import struct
from net_dhcp_transport import ARP,BROADCAST_MAC,IPV4
from net_dns_transport import parse_udp,host_udp
from net_live_transport import ACK,FIN,PSH,SYN,advance,dns_answer
from net_socket_transport import GUEST,HOST,UDP_PORT,host_tcp
from net_reliability_transport import tcp_fields
from net_static_transport import arp,ethernet
from net_test_transport import EthernetPeer,GUEST_MAC,HOST_MAC

NAME=b"\x04link\x02du\x03net\x04test\0"
RST=4


def payload(phase,count):
    return bytes((phase*31+i*17)&255 for i in range(count))


@dataclass
class Connection:
    phase:int
    sport:int
    guest_base:int
    host_base:int
    total:int
    received:int=0
    echo_sent:int=0
    echo_acked:int=0
    handshake:bool=False
    guest_fin:bool=False
    host_fin:bool=False

    def guest_next(self):return advance(self.guest_base,self.received+int(self.guest_fin))
    def host_next(self):return advance(self.host_base,self.echo_sent+int(self.host_fin))


class NetLinkRecoveryPeer(EthernetPeer):
    addresses=(GUEST,GUEST)
    dns_servers=(HOST,HOST)
    dns_ttl=30
    # Static mode advances only on a second real probe cycle; DHCP overrides
    # this with a newly validated DISCOVER and DORA transaction.
    probe_starts_epoch=True
    def __init__(self,workdir):
        super().__init__(workdir)
        self.done=threading.Event()
        self.phase=0
        self.probes=[0,0]
        self.announcements=[0,0]
        self.dns=[0,0]
        self.dns_answers=[]
        self.dns_transactions=[]
        self.udp=[0,0]
        self.udp_bytes=[0,0]
        self.stream=None
        self.old=None
        self.fresh=None
        self.reprobed_at=None
        self.started=time.monotonic()
        self.finished=None
        self.tcp_connections=0
        self.tcp_duplicate_bytes=0

    def identity(self,stream):
        return {"source_ip":".".join(map(str,self.addresses[stream.phase])),"source_port":stream.sport,"guest_initial_data_sequence":stream.guest_base,"peer_initial_data_sequence":stream.host_base,"guest_bytes":stream.received,"peer_echo_bytes_acked":stream.echo_acked,"guest_fin":stream.guest_fin,"peer_fin":stream.host_fin}

    def _completed(self):
        return (not self.errors and self.phase==1 and self.probes==[3,3] and all(x>=1 for x in self.announcements) and self.dns==[1,1] and self.udp==[1,1] and self.udp_bytes==[48,96] and self.tcp_connections==2 and self.old is not None and self.fresh is not None and self.stream is None)

    def wait_complete(self,timeout):return self.done.wait(timeout) and self._completed()

    def _finish_exchange(self):
        if not self._completed():self.errors.append(f"incomplete carrier exercise phase={self.phase} probes={self.probes} announcements={self.announcements} dns={self.dns} udp={self.udp} connections={self.tcp_connections}")
        return {"protocols":["ARP","IPv4","TCP","UDP","DNS"],"phase_arp_probes":self.probes,"phase_arp_announcements":self.announcements,"same_name_a_queries":self.dns,"dns_answers":self.dns_answers,"dns_transactions":self.dns_transactions,"phase_udp_echoes":self.udp,"phase_udp_bytes":self.udp_bytes,"tcp_connections":self.tcp_connections,"old_open_connection":self.old,"fresh_closed_connection":self.fresh,"tcp_duplicate_bytes":self.tcp_duplicate_bytes,"host_reprobe_seconds_from_peer_start":self.reprobed_at-self.started if self.reprobed_at is not None else None,"peer_elapsed_seconds":self.finished-self.started if self.finished is not None else None}

    def _exchange(self,connection:socket.socket):
        try:
            while not self._stop.is_set() and not self._completed():
                if not select.select([connection],[],[],0.1)[0]:continue
                f=self._receive(connection)
                if f[12:14]==ARP:self._arp(connection,f);continue
                if f[12:14]!=IPV4:continue # unrelated stock IPv6 control is out of scope
                self._ipv4(connection,f)
            if self._completed():self.finished=time.monotonic()
        finally:self.done.set()
        self._stop.wait()

    def _ipv4(self,c,f):
        if self.probes[self.phase]!=3 or not self.announcements[self.phase]:
            raise ValueError("IP traffic before actual address probe and announcement")
        if f[23]==17:self._udp(c,f)
        elif f[23]==6:self._tcp(c,f)
        else:raise ValueError("unexpected IPv4 protocol")

    def _begin_next_epoch(self):
        s=self.stream
        if (self.phase!=0 or s is None or s.phase!=0 or not s.handshake
                or s.received!=64 or s.echo_acked!=64 or s.guest_fin or s.host_fin
                or self.dns[0]!=1 or self.udp[0]!=1 or self.probes[0]!=3
                or not self.announcements[0]):
            raise ValueError("new carrier epoch without verified pre-loss open connection")
        self.old=self.identity(s); self.stream=None; self.phase=1

    def _arp(self,c,f):
        guest=self.addresses[self.phase]
        if f==ethernet(BROADCAST_MAC,GUEST_MAC,ARP,arp(1,GUEST_MAC,bytes(4),bytes(6),guest)):
            if self.phase==0 and self.probes[0]==3 and self.probe_starts_epoch:
                self._begin_next_epoch()
            self.probes[self.phase]+=1
            if self.phase==1 and self.probes[1]==1:self.reprobed_at=time.monotonic()
            if self.probes[self.phase]>3:raise ValueError("unexpected additional probe cycle")
        elif f==ethernet(BROADCAST_MAC,GUEST_MAC,ARP,arp(1,GUEST_MAC,guest,bytes(6),guest)):
            if self.probes[self.phase]!=3:raise ValueError("announcement before three probes")
            self.announcements[self.phase]+=1
        else:
            for host in (HOST,self.dns_servers[self.phase]):
                if f==ethernet(BROADCAST_MAC,GUEST_MAC,ARP,arp(1,GUEST_MAC,guest,bytes(6),host)):
                    self._send(c,ethernet(GUEST_MAC,HOST_MAC,ARP,arp(2,HOST_MAC,host,GUEST_MAC,guest)))
                    return True
            return False
        return True

    def _udp(self,c,f):
        guest=self.addresses[self.phase]
        dst,sport,dport,data=parse_udp(f,guest=guest)
        if sport<49152:raise ValueError("unexpected UDP endpoint")
        if dport==53:
            if dst!=self.dns_servers[self.phase] or len(data)<12 or data[2:12]!=struct.pack("!5H",0x0100,1,0,0,0):
                raise ValueError("wrong DNS endpoint or query header")
            q=data[12:];answer=10+self.phase
            if q==NAME+b"\0\1\0\1":
                self.dns[self.phase]+=1
                if self.dns[self.phase]>1:raise ValueError("cached DNS name queried twice on same carrier epoch")
                self.dns_answers.append(f"192.0.2.{answer}")
                self.dns_transactions.append({"client":".".join(map(str,guest)),
                    "server":".".join(map(str,dst)),"answer":self.dns_answers[-1],
                    "ttl_seconds":self.dns_ttl})
                result=bytearray(dns_answer(data,q,answer,False))
                struct.pack_into("!I",result,len(result)-10,self.dns_ttl)
            elif q==NAME+b"\0\x1c\0\1" and data[2:12]==struct.pack("!5H",0x0100,1,0,0,0):
                result=data[:2]+struct.pack("!5H",0x8180,1,0,0,0)+q
            else:raise ValueError("unexpected DNS query")
            self._send(c,host_udp(dst,53,sport,result,guest=guest))
        elif dport==UDP_PORT:
            n=48 if self.phase==0 else 96
            if dst!=HOST or data!=payload(self.phase+1,n) or self.udp[self.phase] or self.dns[self.phase]!=1:raise ValueError("wrong or stale UDP datagram")
            self.udp[self.phase]+=1;self.udp_bytes[self.phase]+=n
            self._send(c,host_udp(HOST,UDP_PORT,sport,bytes(x^0xa5 for x in data),guest=guest))
        else:raise ValueError("unexpected UDP port")

    def _tcp(self,c,f):
        guest=self.addresses[self.phase]
        sport,seq,ack,flags,win,data=tcp_fields(f,guest=guest)
        if flags&RST:raise ValueError("unexpected TCP reset during ordinary carrier cycle")
        if flags&SYN:
            if flags!=SYN or ack or data or self.dns[self.phase]!=1:raise ValueError("unexpected SYN")
            if self.stream is None:
                if self.tcp_connections!=self.phase:raise ValueError("extra TCP connection in carrier epoch")
                gb=advance(seq,1)
                if self.phase and self.old and (sport,gb)==(self.old["source_port"],self.old["guest_initial_data_sequence"]):raise ValueError("old TCP identity reused after carrier loss")
                self.stream=Connection(self.phase,sport,gb,0x51000001+self.phase*0x200000,64 if self.phase==0 else 128)
                self.tcp_connections+=1
            s=self.stream
            if s.sport!=sport or s.guest_base!=advance(seq,1) or s.handshake:raise ValueError("unexpected concurrent SYN")
            self._send(c,host_tcp(sport,advance(s.host_base,-1),s.guest_base,SYN|ACK,window=4096,guest=guest));return
        s=self.stream
        if s is None:
            if self.fresh is not None and flags==ACK and not data:return
            raise ValueError("TCP data without active carrier connection")
        if s.sport!=sport or not flags&ACK or flags&~(ACK|PSH|FIN):raise ValueError("unexpected TCP endpoint/flags, possible stale descriptor traffic")
        if not s.handshake:
            if seq!=s.guest_base or ack!=s.host_base:raise ValueError("handshake ACK mismatch")
            s.handshake=True
        a=(ack-s.host_base)&0xffffffff
        if a<=s.echo_sent+int(s.host_fin):s.echo_acked=max(s.echo_acked,a)
        elif a<0x80000000:raise ValueError("ACK beyond echo bytes")
        if s.host_fin and s.echo_acked==s.total+1:
            if s.phase!=1 or data or flags&FIN:raise ValueError("bad final ACK")
            # Count data ACKed separately from the sequence-consuming FIN.
            self.fresh=self.identity(s);self.fresh["peer_echo_bytes_acked"]=s.total
            self.stream=None;return
        offset=(seq-s.guest_base)&0xffffffff
        if data:
            expected=payload(s.phase+1,s.total)
            if offset+len(data)>s.total or data!=expected[offset:offset+len(data)] or offset>s.received:raise ValueError("wrong, out-of-order, or stale TCP payload")
            earlier=min(len(data),s.received-offset);self.tcp_duplicate_bytes+=earlier
            s.received=max(s.received,offset+len(data))
        if flags&FIN:
            if s.phase!=1 or offset+len(data)!=s.total or s.received!=s.total:raise ValueError("old connection closed by packet or premature fresh FIN")
            s.guest_fin=True
        end=min(s.received,s.echo_acked+win)
        if end>s.echo_sent:
            echoed=bytes(x^0xa5 for x in payload(s.phase+1,s.total)[s.echo_sent:end])
            self._send(c,host_tcp(s.sport,advance(s.host_base,s.echo_sent),s.guest_next(),ACK|PSH,echoed,window=4096,guest=guest));s.echo_sent=end;return
        if s.guest_fin and s.echo_acked==s.total and not s.host_fin:
            self._send(c,host_tcp(s.sport,s.host_next(),s.guest_next(),FIN|ACK,window=4096,guest=guest));s.host_fin=True;return
        if data or flags&FIN:self._send(c,host_tcp(s.sport,s.host_next(),s.guest_next(),ACK,window=4096,guest=guest))
