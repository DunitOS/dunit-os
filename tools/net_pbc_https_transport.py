"""Isolated localhost Ethernet/DHCP/OpenSSL HTTPS package fixture.

The fixture serves one independently reviewed capsule only. TCP sends are paced
by exact cumulative ACKs so real multi-record package bodies cannot overwhelm
an unadvertised window; no host Internet connection is used.
"""
from __future__ import annotations

import hashlib
from pathlib import Path
import ssl
from threading import Event

from net_dhcp_transport import (NetDhcpPeer, ARP, IPV4, BROADCAST_MAC, ZERO,
    SERVER, BROADCAST, OFFER, REQUEST, ACK as DHCP_ACK, parse_request, reply)
from net_dns_transport import DNS_PORT, host_udp, parse_tcp, parse_udp
from net_live_transport import ACK, FIN, PSH, SYN, advance, dns_answer
from net_static_transport import arp, ethernet
from net_test_transport import GUEST_MAC, HOST_MAC
from net_https_transport import GUEST, DNS_HOST, HTTPS_HOST, Q_HTTPS, host_tcp_tls, MSS, RST

from pbc_network_fixture import BUNDLE_SHA as EXPECTED, BUNDLE_SIZE as SIZE, ROUTE, SOURCE_SIZE, SOURCE_SHA, SOURCE_ROUTE, ZLIB_SOURCE_SIZE, ZLIB_SOURCE_SHA, ZLIB_SOURCE_ROUTE

class PbcHttpsPeer(NetDhcpPeer):
    def __init__(self,workdir:Path,fixture:Path,mode:str):
        super().__init__(workdir)
        if fixture.is_symlink() or not fixture.is_dir() or mode not in ("good","corrupt","redirect","source","source-corrupt","source-redirect","source-host-redirect","source-oversize","zlib-source","zlib-source-corrupt"):
            raise ValueError("isolated HTTPS fixture arguments")
        if mode in ("zlib-source","zlib-source-corrupt"):
            filename,size,expected,self.route="zlib-source.tar.gz",ZLIB_SOURCE_SIZE,ZLIB_SOURCE_SHA,ZLIB_SOURCE_ROUTE
        elif mode.startswith("source"):
            filename,size,expected,self.route="bzip2-source.tar.gz",SOURCE_SIZE,SOURCE_SHA,SOURCE_ROUTE
        else:
            filename,size,expected,self.route="bzip2.bundle",SIZE,EXPECTED,ROUTE
        for name in (filename,"server.pem","server.key"):
            p=fixture/name
            if p.is_symlink() or not p.is_file():raise ValueError("nonregular HTTPS fixture input")
        p=fixture/filename
        if p.stat().st_size!=size:raise ValueError("unexpected package extent")
        self.body=p.read_bytes()
        if hashlib.sha256(self.body).hexdigest()!=expected:raise ValueError("unexpected package digest")
        self.mode=mode
        self.context=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        self.context.minimum_version=ssl.TLSVersion.TLSv1_3
        self.context.maximum_version=ssl.TLSVersion.TLSv1_3
        self.context.load_cert_chain(fixture/"server.pem",fixture/"server.key")
        self._wire_stages=set();self.complete=Event();self._payload_sent=0;self._firmware_preboot=0

    def _receive(self,connection):
        # OVMF may emit this exact IPv6 multicast listener report before the
        # guest's IPv4 DHCP. Ignore only the exact known firmware MLD/NS
        # frames, never generic unexpected traffic.
        mld=bytes.fromhex("3333ff12345652540012345686dd600000000020000100000000000000000000000000000000ff0200000000000000000001ff1234563a00050200000100830017d300000000ff0200000000000000000001ff123456")
        ns=bytes.fromhex("3333ff12345652540012345686dd6000000000183aff00000000000000000000000000000000ff0200000000000000000001ff1234568700c40200000000fe80000000000000505400fffe123456")
        while True:
            frame=super()._receive(connection)
            if self._packets<=12:
                with (self.workdir/"first-frames.txt").open("a") as f:f.write(frame.hex()+"\n")
            if frame not in (mld,ns) or self._wire_stages or self._firmware_preboot>=4:return frame
            self._firmware_preboot+=1

    def wait_complete(self,timeout):
        return self.complete.wait(timeout) and {"dhcp","dns","tls","request","response_acked"} <= self._wire_stages

    def _exchange(self,connection):
        try:
            first=self._discover(connection)
            if not self._settle_initial_link():return
            discover=self._discover(connection)
            if discover.xid!=first.xid:raise ValueError("DHCP transaction changed")
            options=dict(include_routes=False,dns=DNS_HOST,lease_seconds=600,renew_seconds=300,rebind_seconds=500)
            self._send(connection,reply(OFFER,discover.xid,GUEST,**options))
            request=parse_request(self._receive(connection),REQUEST,ZERO,BROADCAST)
            if request.xid!=discover.xid or request.options.get(50)!=GUEST or request.options.get(54)!=SERVER:
                raise ValueError("DHCP selected wrong offer")
            self._send(connection,reply(DHCP_ACK,request.xid,GUEST,**options))
            for _ in range(3):self._expect_acd(connection,GUEST,ZERO)
            self._expect_acd(connection,GUEST,GUEST)
            self._wire_stages.add("dhcp")
            self._serve(connection)
        except (ValueError,OSError) as exc:
            (self.workdir/"net-peer-error.txt").write_text(str(exc)+"\n")
            raise
        finally:self.complete.set()

    def _http(self,buf):
        end=buf.find(b"\r\n\r\n")
        if end<0:
            if len(buf)>8192:raise ValueError("overlong HTTP request")
            return None
        if len(buf)!=end+4:raise ValueError("unexpected HTTP request body")
        lines=bytes(buf[:end]).decode("ascii").split("\r\n")
        if lines[0]!=f"GET {self.route} HTTP/1.1":raise ValueError("unexpected package request route")
        headers={}
        for line in lines[1:]:
            name,sep,value=line.partition(":")
            name=name.lower()
            if not sep or name in headers:raise ValueError("invalid or duplicate request header")
            headers[name]=value.strip()
        if headers.get("host")!="https.du.net.test" or headers.get("accept-encoding")!="identity":
            raise ValueError("package request host/encoding mismatch")
        buf.clear();self._wire_stages.add("request")
        if self.mode=="redirect":
            return b"HTTP/1.1 302 Found\r\nLocation: http://https.du.net.test/pbc/bzip2.bundle\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        if self.mode in ("source-redirect","source-host-redirect"):
            location=("http://https.du.net.test"+SOURCE_ROUTE if self.mode=="source-redirect"
                      else "https://other.invalid"+SOURCE_ROUTE)
            return f"HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".encode()
        # Oversized Content-Length is rejected before the body is admitted.
        if self.mode=="source-oversize":
            return f"HTTP/1.1 200 OK\r\nContent-Length: {len(self.body)+1}\r\nConnection: close\r\n\r\n".encode()
        body=self.body if self.mode in ("good","source","zlib-source") else self.body[:-1]+bytes([self.body[-1]^1])
        return f"HTTP/1.1 200 OK\r\nContent-Length: {len(body)}\r\nConnection: close\r\n\r\n".encode()+body

    def _serve(self,connection):
        state=None
        host_isn=0x63000000
        while not self._stop.is_set():
            frame=self._receive(connection);eth=frame[12:14]
            if eth==ARP:
                if frame==ethernet(BROADCAST_MAC,GUEST_MAC,ARP,arp(1,GUEST_MAC,GUEST,bytes(6),GUEST)):
                    self._acd_announcements+=1
                    if self._acd_announcements==2 and "response_acked" in self._wire_stages:
                        self.complete.set();self._stop.wait();return
                    continue
                for address in (DNS_HOST,HTTPS_HOST):
                    if frame==ethernet(BROADCAST_MAC,GUEST_MAC,ARP,arp(1,GUEST_MAC,GUEST,bytes(6),address)):
                        self._send(connection,ethernet(GUEST_MAC,HOST_MAC,ARP,arp(2,HOST_MAC,address,GUEST_MAC,GUEST)))
                        break
                continue
            if eth!=IPV4:continue
            if frame[23]==17:
                dst,sport,dport,dns=parse_udp(frame)
                if dst!=DNS_HOST or dport!=DNS_PORT or Q_HTTPS not in dns:raise ValueError("unexpected package DNS request")
                self._send(connection,host_udp(DNS_HOST,DNS_PORT,sport,dns_answer(dns,Q_HTTPS,2,False)))
                self._wire_stages.add("dns");continue
            if frame[23]!=6:continue
            dst,sport,dport,seq,ack,flags,data=parse_tcp(frame)
            if dst!=HTTPS_HOST or dport!=443:raise ValueError("unexpected HTTPS peer destination")
            if flags&SYN:
                if state is not None:raise ValueError("unexpected second package TCP connection")
                incoming,outgoing=ssl.MemoryBIO(),ssl.MemoryBIO()
                state={"sport":sport,"recv":advance(seq,1),"send":advance(host_isn,1),"ack":host_isn,
                       "in":incoming,"out":outgoing,"tls":self.context.wrap_bio(incoming,outgoing,server_side=True),
                       "handshake":False,"http":bytearray(),"pending":bytearray(),"response":False,"fin":False}
                self._send(connection,host_tcp_tls(443,sport,host_isn,state["recv"],SYN|ACK));continue
            if state is None or sport!=state["sport"]:raise ValueError("unexpected HTTPS TCP flow")
            if flags&RST:
                if "response_acked" not in self._wire_stages:raise ValueError("premature TCP reset")
                continue
            if flags&ACK:
                # Exact acknowledgement or repeated previous cumulative ACK.
                if ack==state["send"]:state["ack"]=ack
                elif ack!=state["ack"]:raise ValueError("unexpected TCP acknowledgement")
            if data and seq==state["recv"]:
                state["recv"]=advance(seq,len(data));state["in"].write(data)
                if not state["handshake"]:
                    try:state["tls"].do_handshake();state["handshake"]=True;self._wire_stages.add("tls")
                    except ssl.SSLWantReadError:pass
                if state["handshake"]:
                    while True:
                        try:
                            plain=state["tls"].read(4096)
                            if not plain:break
                            if state["response"]:raise ValueError("more than one package request")
                            state["http"].extend(plain)
                        except ssl.SSLWantReadError:break
                        except ssl.SSLZeroReturnError:break
                    response=self._http(state["http"]) if not state["response"] else None
                    if response is not None:
                        for at in range(0,len(response),16384):state["tls"].write(response[at:at+16384])
                        state["response"]=True;self._payload_sent=len(response)
                state["pending"].extend(state["out"].read())
            if flags&FIN and seq==state["recv"]:
                state["recv"]=advance(state["recv"],1)
                if not state["fin"] and state["ack"]==state["send"] and not state["pending"]:
                    self._send(connection,host_tcp_tls(443,sport,state["send"],state["recv"],FIN|ACK));state["send"]=advance(state["send"],1);state["fin"]=True
                else:self._send(connection,host_tcp_tls(443,sport,state["send"],state["recv"],ACK))
                continue
            if state["pending"] and state["ack"]==state["send"]:
                chunk=bytes(state["pending"][:MSS]);del state["pending"][:len(chunk)]
                self._send(connection,host_tcp_tls(443,sport,state["send"],state["recv"],PSH|ACK,chunk))
                state["send"]=advance(state["send"],len(chunk))
            elif data:
                self._send(connection,host_tcp_tls(443,sport,state["send"],state["recv"],ACK))
            if state["response"] and not state["pending"] and state["ack"]==state["send"]:
                self._wire_stages.add("response_acked")
                if self._acd_announcements==2:
                    self.complete.set();self._stop.wait();return

    def _finish_exchange(self):
        required={"dhcp","dns","tls","request","response_acked"}
        if not required<=self._wire_stages or self._acd_probes!=3 or self._acd_announcements!=2:
            self.errors.append("incomplete actual package network exchange")
        return {"protocols":["DHCPv4","ARP","DNS","TCP","TLS 1.3 (OpenSSL)","HTTP/1.1"],
                "stages":sorted(self._wire_stages),"mode":self.mode,"http_response_bytes":self._payload_sent,
                "acd_probes":self._acd_probes,"acd_announcements":self._acd_announcements,"firmware_preboot":self._firmware_preboot}
