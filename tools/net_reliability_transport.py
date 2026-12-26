"""Ordinary isolated IPv4 peer: deterministic multi-MiB echo, normal reconnect,
DNS, UDP, and one intentionally unanswered datagram. No external traffic or
malformed traffic; bounded TCP state, window, retransmission and wire oracle.
"""
from __future__ import annotations
from dataclasses import dataclass, field
import select
import socket
import struct
import threading
import time
from net_dhcp_transport import ARP, BROADCAST_MAC, IPV4
from net_dns_transport import parse_udp, host_udp
from net_live_transport import ACK, FIN, PSH, SYN, advance, dns_answer, pseudo
from net_socket_transport import GUEST, HOST, TCP_PORT, UDP_PORT, guest_transport, host_tcp
from net_static_transport import arp, ethernet
from net_test_transport import EthernetPeer, GUEST_MAC, HOST_MAC, checksum

ROUNDS = 26
LONG = 1024 * 1024
SHORT = 64
TOTAL = 2 * LONG + 24 * SHORT
SILENT_PORT = 5434
MSS = 1460
RX_WINDOW = 16384
RTO = 0.75
MAX_RETRIES = 12
RST = 4
NAMES = [b"\x03" + f"r{i:02}".encode() + b"\x02du\x03net\x04test\0" for i in range(ROUNDS)]


def data_at(round_no: int, start: int, count: int, *, echo: bool = False) -> bytes:
    return bytes((((round_no * 17 + i * 31) ^ (i >> 8)) & 255) ^ (0xa5 if echo else 0)
                 for i in range(start, start + count))


def tcp_fields(frame: bytes, *, guest: bytes = GUEST):
    p = guest_transport(frame, 6, guest=guest)
    if len(p) < 20:
        raise ValueError("short TCP")
    sport, dport, seq, ack, off, flags, win, _, urgent = struct.unpack("!HHIIBBHHH", p[:20])
    head = (off >> 4) * 4
    if (sport < 49152 or dport != TCP_PORT or off & 15 or urgent or
            not 20 <= head <= len(p) or checksum(pseudo(guest, HOST, 6, len(p)) + p)):
        raise ValueError("TCP checksum/tuple/header mismatch")
    return sport, seq, ack, flags, win, p[head:]


@dataclass
class Stream:
    round_no: int
    sport: int
    guest_base: int
    host_base: int
    total: int
    started: float
    last_progress: float
    window: int
    received: int = 0
    sent: int = 0
    acked: int = 0
    handshake: bool = False
    guest_fin: bool = False
    host_fin: bool = False
    pending: dict[int, bytes] = field(default_factory=dict)
    retries: int = 0
    retransmissions: int = 0

    def guest_next(self) -> int:
        return advance(self.guest_base, self.received + int(self.guest_fin))

    def host_next(self) -> int:
        return advance(self.host_base, self.sent + int(self.host_fin))


class NetReliabilityPeer(EthernetPeer):
    def __init__(self, workdir):
        super().__init__(workdir)
        self.done = threading.Event()
        self.stream: Stream | None = None
        self.records: list[dict] = []
        self.dns_names: set[int] = set()
        self.dns_queries = 0
        self.udp_rounds: set[int] = set()
        self.udp_datagrams = 0
        self.silent = 0
        self.probes = 0
        self.announcements = 0
        self.started: float | None = None
        self.finished: float | None = None
        self.peak_pending = 0
        self.peak_outstanding = 0

    def wait_complete(self, timeout: float) -> bool:
        return self.done.wait(timeout) and self._completed()

    def _completed(self) -> bool:
        return (not self.errors and len(self.records) == ROUNDS and self.stream is None and
                self.dns_names == set(range(ROUNDS)) and self.udp_rounds == set(range(ROUNDS)) and self.silent == 1)

    def _finish_exchange(self):
        if not self._completed():
            self.errors.append(f"incomplete reliability exchange: rounds={len(self.records)} dns={len(self.dns_names)} udp={len(self.udp_rounds)} silent={self.silent}")
        tx = sum(r["guest_bytes"] for r in self.records)
        rx = sum(r["peer_echo_bytes_acked"] for r in self.records)
        elapsed = (self.finished - self.started) if self.finished is not None and self.started is not None else None
        return {"protocols":["ARP","IPv4","TCP","UDP","DNS"],"rounds":self.records,
                "guest_tcp_payload_bytes":tx,"guest_acknowledged_echo_bytes":rx,
                "dns_distinct_names":len(self.dns_names),"dns_queries":self.dns_queries,
                "udp_rounds":len(self.udp_rounds),"udp_datagrams":self.udp_datagrams,
                "udp_silent_datagrams":self.silent,"arp_probes":self.probes,"arp_announcements":self.announcements,
                "peak_out_of_order_bytes":self.peak_pending,"peak_echo_outstanding_bytes":self.peak_outstanding,
                "peer_elapsed_seconds":elapsed,"aggregate_payload_bytes_per_second":(tx+rx)/elapsed if elapsed else None}

    def _exchange(self, connection: socket.socket):
        try:
            while not self._stop.is_set() and not self._completed():
                if select.select([connection], [], [], 0.1)[0]:
                    frame = self._receive(connection)
                    kind = frame[12:14]
                    if kind == ARP:
                        if frame == ethernet(BROADCAST_MAC,GUEST_MAC,ARP,arp(1,GUEST_MAC,bytes(4),bytes(6),GUEST)):
                            self.probes += 1
                        elif frame == ethernet(BROADCAST_MAC,GUEST_MAC,ARP,arp(1,GUEST_MAC,GUEST,bytes(6),GUEST)):
                            self.announcements += 1
                        elif frame == ethernet(BROADCAST_MAC,GUEST_MAC,ARP,arp(1,GUEST_MAC,GUEST,bytes(6),HOST)):
                            self._send(connection,ethernet(GUEST_MAC,HOST_MAC,ARP,arp(2,HOST_MAC,HOST,GUEST_MAC,GUEST)))
                        continue
                    if kind != IPV4:
                        continue  # stock netd's independent IPv6 control traffic is out of scope
                    if self.probes < 3 or not self.announcements:
                        raise ValueError("IP traffic before static address proof")
                    if frame[23] == 17:
                        self._udp(connection, frame)
                    elif frame[23] == 6:
                        self._tcp(connection,frame)
                    else:
                        raise ValueError("unexpected IPv4 protocol in private reliability fixture")
                else:
                    self._retry(connection)
            if self._completed(): self.finished = time.monotonic()
        finally:
            self.done.set()
        self._stop.wait()

    def _udp(self, connection, frame):
        dst, sport, dport, data = parse_udp(frame)
        if dst != HOST or sport < 49152:
            raise ValueError("unexpected UDP endpoint")
        if dport == 53:
            if len(data) < 16:
                raise ValueError("short DNS question")
            question = data[12:]
            name, qtype, qclass = question[:-4], int.from_bytes(question[-4:-2],"big"), int.from_bytes(question[-2:],"big")
            if name not in NAMES or qclass != 1 or qtype not in (1,28):
                raise ValueError("unexpected DNS question")
            round_no = NAMES.index(name)
            self.dns_queries += 1
            if qtype == 1:
                self.dns_names.add(round_no)
                answer = dns_answer(data,question,1,False)
            else:
                if data[2:12] != struct.pack("!5H",0x0100,1,0,0,0):
                    raise ValueError("unexpected AAAA DNS header")
                answer = data[:2] + struct.pack("!5H",0x8180,1,0,0,0) + question
            self._send(connection,host_udp(HOST,53,sport,answer))
        elif dport == UDP_PORT:
            r = len(self.records)
            if r >= ROUNDS or r not in self.dns_names or data != data_at(r,0,128):
                raise ValueError("unexpected UDP payload/order")
            self.udp_rounds.add(r); self.udp_datagrams += 1
            self._send(connection,host_udp(HOST,UDP_PORT,sport,bytes(x^0xa5 for x in data)))
        elif dport == SILENT_PORT:
            if len(self.records)!=1 or data!=b"ordinary-unanswered-datagram" or self.silent:
                raise ValueError("unexpected timeout datagram")
            self.silent += 1  # ordinary endpoint is silent, no packet injection
        else:
            raise ValueError("unexpected UDP port")

    def _send_ack(self,connection,s: Stream):
        self._send(connection,host_tcp(s.sport,s.host_next(),s.guest_next(),ACK,window=RX_WINDOW))

    def _flush(self,connection,s: Stream):
        # Never exceed the guest's advertised unscaled receive window. The
        # host intentionally sends no TCP window-scale option during SYN-ACK.
        end=min(s.received,s.acked+s.window)
        emitted=False
        while s.sent < end:
            n=min(MSS,end-s.sent)
            self._send(connection,host_tcp(s.sport,advance(s.host_base,s.sent),s.guest_next(),ACK|PSH,data_at(s.round_no,s.sent,n,echo=True),window=RX_WINDOW))
            s.sent+=n;emitted=True
            self.peak_outstanding=max(self.peak_outstanding,s.sent-s.acked)
        if s.guest_fin and s.acked==s.total and not s.host_fin:
            self._send(connection,host_tcp(s.sport,advance(s.host_base,s.sent),s.guest_next(),FIN|ACK,window=RX_WINDOW))
            s.host_fin=True;emitted=True
        if emitted: s.last_progress=time.monotonic()
        return emitted

    def _tcp(self,connection,frame):
        sport,seq,ack,flags,window,data=tcp_fields(frame)
        if flags & RST: raise ValueError("unexpected connection reset in ordinary stream")
        if flags & SYN:
            if flags!=SYN or ack or data: raise ValueError("unexpected SYN")
            if self.stream is None:
                r=len(self.records)
                if r>=ROUNDS or r not in self.dns_names or r not in self.udp_rounds or (r==1 and self.silent!=1):
                    raise ValueError("unexpected connection order")
                now=time.monotonic()
                if self.started is None:self.started=now
                self.stream=Stream(r,sport,advance(seq,1),0x51000001+r*0x200000,LONG if r<2 else SHORT,now,now,window)
            s=self.stream
            if s.sport!=sport or s.guest_base!=advance(seq,1) or s.handshake:
                raise ValueError("unexpected concurrent/reused SYN")
            self._send(connection,host_tcp(sport,advance(s.host_base,-1),s.guest_base,SYN|ACK,window=RX_WINDOW));return
        s=self.stream
        if s is None:
            # A normal duplicate final ACK after a prior completed close does
            # not create a new stream or increase payload/round counts.
            if flags==ACK and not data:return
            raise ValueError("TCP segment without active connection")
        if s.sport!=sport or flags & ~(ACK|PSH|FIN) or not flags & ACK:
            raise ValueError("unexpected TCP flags/endpoint")
        if not s.handshake:
            if ack!=s.host_base or seq!=s.guest_base:raise ValueError("TCP SYN ACK mismatch")
            s.handshake=True
        acked=(ack-s.host_base)&0xffffffff
        if acked <= s.sent+int(s.host_fin):
            if acked>s.acked:
                s.acked=acked; s.last_progress=time.monotonic(); s.retries=0
        elif acked < 0x80000000:
            raise ValueError("TCP ACK beyond sent data")
        s.window=window
        if s.host_fin and s.acked==s.total+1:
            if data or flags&FIN:raise ValueError("unexpected data after final ACK")
            self.records.append({"round":s.round_no,"guest_bytes":s.received,"peer_echo_bytes_acked":s.total,"elapsed_seconds":time.monotonic()-s.started,"retransmissions":s.retransmissions})
            self.stream=None;return
        offset=(seq-s.guest_base)&0xffffffff
        if data:
            if offset>=s.total or offset+len(data)>s.total or data!=data_at(s.round_no,offset,len(data)):
                raise ValueError("TCP deterministic payload mismatch")
            if offset>s.received:
                if offset-s.received>RX_WINDOW:raise ValueError("TCP receive gap outside bound")
                previous=s.pending.setdefault(offset,data)
                if previous!=data or sum(map(len,s.pending.values()))>RX_WINDOW:raise ValueError("TCP pending bound/mismatch")
                self.peak_pending=max(self.peak_pending,sum(map(len,s.pending.values())))
            elif offset+len(data)>s.received:
                s.received=offset+len(data)
                while s.received in s.pending:
                    s.received+=len(s.pending.pop(s.received))
        if flags&FIN:
            if offset+len(data)!=s.total or s.received!=s.total:raise ValueError("TCP FIN before exact payload")
            s.guest_fin=True
        emitted=self._flush(connection,s)
        if (data or flags&FIN) and not emitted:self._send_ack(connection,s)

    def _retry(self,connection):
        s=self.stream
        if s is None or time.monotonic()-s.last_progress < RTO:return
        if not s.handshake:
            self._send(connection,host_tcp(s.sport,advance(s.host_base,-1),s.guest_base,SYN|ACK,window=RX_WINDOW))
        elif s.acked < s.sent:
            n=min(MSS,s.sent-s.acked)
            self._send(connection,host_tcp(s.sport,advance(s.host_base,s.acked),s.guest_next(),ACK|PSH,data_at(s.round_no,s.acked,n,echo=True),window=RX_WINDOW))
        elif s.host_fin and s.acked==s.total:
            self._send(connection,host_tcp(s.sport,advance(s.host_base,s.sent),s.guest_next(),FIN|ACK,window=RX_WINDOW))
        else:return
        s.retries+=1;s.retransmissions+=1;s.last_progress=time.monotonic()
        if s.retries>MAX_RETRIES:raise ValueError("bounded normal peer retransmission exhausted")
