"""Strict, isolated two-origin TLS peer for the optional reviewed release route.

Reuse the package fixture's DHCP/ARP handshake. Both origin names map to the
emulated TEST-NET endpoint, with distinct SNI-checked TLS contexts and fresh
TCP flows. No public traffic, proxy certificate or signed production URL.
"""
import hashlib
import ssl
from threading import Event
from net_pbc_https_transport import PbcHttpsPeer
from net_dhcp_transport import NetDhcpPeer, ARP, IPV4, BROADCAST_MAC
from net_dns_transport import DNS_PORT, host_udp, parse_tcp, parse_udp
from net_live_transport import ACK, FIN, PSH, SYN, advance, dns_answer
from net_static_transport import arp, ethernet
from net_test_transport import GUEST_MAC, HOST_MAC
from net_https_transport import GUEST, DNS_HOST, HTTPS_HOST, host_tcp_tls, MSS, RST
from pbc_github_fixture import *
from pbc_network_fixture import SOURCE_SIZE,SOURCE_SHA,BUNDLE_SIZE,BUNDLE_SHA

def question(host):
    return b"".join(bytes([len(part)])+part.encode("ascii") for part in host.split("."))+b"\x00\x00\x01\x00\x01"

class PbcGithubPeer(PbcHttpsPeer):
    def __init__(self,workdir,fixture,mode):
        NetDhcpPeer.__init__(self,workdir)
        if mode not in MODES or fixture.is_symlink() or not fixture.is_dir():raise ValueError("invalid private redirect fixture")
        bundle=mode=="github-bundle"
        p=fixture/("bzip2.bundle" if bundle else "bzip2-source.tar.gz")
        size,sha=(BUNDLE_SIZE,BUNDLE_SHA) if bundle else (SOURCE_SIZE,SOURCE_SHA)
        if p.is_symlink() or not p.is_file() or p.stat().st_size!=size:raise ValueError("invalid package fixture")
        self.body=p.read_bytes()
        if hashlib.sha256(self.body).hexdigest()!=sha:raise ValueError("unexpected pinned package")
        self.mode=mode;self.route=BUNDLE_PATH if bundle else SOURCE_PATH
        self.expected=2 if mode in TWO_HOPS else 1
        self.hosts=(ORIGIN,ASSETS)[:self.expected];self.contexts=[]
        self.sni=[];self.questions=[];self.requests=[];self.sent=[]
        self._wire_stages=set();self.complete=Event();self.drained=Event()
        self._payload_sent=0;self._firmware_preboot=0;self.states={}
        for i,host in enumerate(self.hosts):
            ctx=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            ctx.minimum_version=ssl.TLSVersion.TLSv1_3;ctx.maximum_version=ssl.TLSVersion.TLSv1_3
            cert,key=(fixture/f"server-{i}.pem",fixture/f"server-{i}.key")
            if any(p.is_symlink() or not p.is_file() for p in (cert,key)):raise ValueError("invalid local PKI")
            ctx.load_cert_chain(cert,key)
            def check_sni(_sslobj,name,_ctx,expected=host):
                if name!=expected:return ssl.ALERT_DESCRIPTION_UNRECOGNIZED_NAME
                self.sni.append(name)
            ctx.set_servername_callback(check_sni);self.contexts.append(ctx)

    def wait_drained(self,timeout):return self.drained.wait(timeout)
    def wait_complete(self,timeout):
        return self.complete.wait(timeout) and self._complete()

    def _complete(self):
        return (self._acd_announcements==2 and len(self.states)==self.expected
                and self.requests==list(self.hosts) and self.sni==list(self.hosts)
                and self.questions==list(self.hosts) and all(s["acked"] for s in self.states.values()))

    def _http(self,buf,phase):
        end=buf.find(b"\r\n\r\n")
        if end<0:
            if len(buf)>8192:raise ValueError("overlong request")
            return None
        if len(buf)!=end+4:raise ValueError("unexpected request body")
        lines=bytes(buf[:end]).decode("ascii").split("\r\n")
        path=self.route if phase==0 else ASSET_PATH
        if lines[0]!=f"GET {path} HTTP/1.1":raise ValueError("wrong release path or signed query changed")
        headers={}
        for line in lines[1:]:
            name,sep,value=line.partition(":");name=name.lower()
            if not sep or name in headers:raise ValueError("duplicate or malformed header")
            headers[name]=value.strip()
        # The second request is visibly fresh. In particular neither the
        # first response cookie nor any origin-specific header is forwarded.
        if headers!={"host":self.hosts[phase],"user-agent":"dunit-http/0.1",
                     "connection":"close","accept-encoding":"identity"}:
            raise ValueError("unexpected request headers across origin")
        buf.clear();self.requests.append(self.hosts[phase])
        if phase==0:
            loc=TARGET
            if self.mode=="github-http":loc=loc.replace("https://","http://",1)
            elif self.mode=="github-host":loc=loc.replace(ASSETS,"other.invalid")
            elif self.mode=="github-repo":loc=loc.replace(REPO,"1229935469")
            header=f"HTTP/1.1 302 Found\r\nLocation: {loc}\r\n"
            if self.mode=="github-duplicate":header+=f"Location: {loc}\r\n"
            return (header+"Set-Cookie: never-forward=fixture\r\nX-Origin-Token: never-forward\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").encode()
        if self.mode=="github-loop":
            return f"HTTP/1.1 302 Found\r\nLocation: {TARGET}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".encode()
        if self.mode=="github-oversize":
            return f"HTTP/1.1 200 OK\r\nContent-Length: {len(self.body)+1}\r\nConnection: close\r\n\r\n".encode()
        body=self.body if self.mode!="github-corrupt" else self.body[:-1]+bytes([self.body[-1]^1])
        return f"HTTP/1.1 200 OK\r\nContent-Length: {len(body)}\r\nConnection: close\r\n\r\n".encode()+body

    def _serve(self,connection):
        # Same ACK-paced segmentation as the existing single-flow package
        # fixture, with independent connection state for each admitted host.
        while not self._stop.is_set():
            if self._complete():
                self.complete.set()
            try:frame=self._receive(connection)
            except ValueError as e:
                if str(e)=="missing Ethernet length prefix" and self._complete():
                    self.drained.set();return
                raise
            eth=frame[12:14]
            if eth==ARP:
                if frame==ethernet(BROADCAST_MAC,GUEST_MAC,ARP,arp(1,GUEST_MAC,GUEST,bytes(6),GUEST)):
                    self._acd_announcements+=1;continue
                for address in (DNS_HOST,HTTPS_HOST):
                    if frame==ethernet(BROADCAST_MAC,GUEST_MAC,ARP,arp(1,GUEST_MAC,GUEST,bytes(6),address)):
                        self._send(connection,ethernet(GUEST_MAC,HOST_MAC,ARP,arp(2,HOST_MAC,address,GUEST_MAC,GUEST)));break
                continue
            if eth!=IPV4:continue
            if frame[23]==17:
                dst,sport,dport,dns=parse_udp(frame)
                phase=len(self.questions)
                if dst!=DNS_HOST or dport!=DNS_PORT or phase>=self.expected or dns[12:]!=question(self.hosts[phase]):
                    raise ValueError("unapproved or repeated release DNS request")
                self._send(connection,host_udp(DNS_HOST,DNS_PORT,sport,dns_answer(dns,question(self.hosts[phase]),2,False)))
                self.questions.append(self.hosts[phase]);continue
            if frame[23]!=6:continue
            dst,sport,dport,seq,ack,flags,data=parse_tcp(frame)
            if dst!=HTTPS_HOST or dport!=443:raise ValueError("unexpected asset connection destination")
            if flags&SYN:
                phase=len(self.states)
                if phase>=self.expected or sport in self.states or len(self.questions)!=phase+1:
                    raise ValueError("unapproved extra TCP flow")
                incoming,outgoing=ssl.MemoryBIO(),ssl.MemoryBIO()
                host_isn=0x63000000+phase*0x1000000
                state={"phase":phase,"sport":sport,"recv":advance(seq,1),"send":advance(host_isn,1),"ack":host_isn,
                    "in":incoming,"out":outgoing,"tls":self.contexts[phase].wrap_bio(incoming,outgoing,server_side=True),
                    "handshake":False,"http":bytearray(),"pending":bytearray(),"response":False,"fin":False,"acked":False}
                self.states[sport]=state
                self._send(connection,host_tcp_tls(443,sport,host_isn,state["recv"],SYN|ACK));continue
            state=self.states.get(sport)
            if state is None:raise ValueError("unknown release TCP flow")
            if flags&RST:
                if not state["acked"]:raise ValueError("premature TCP reset")
                continue
            if flags&ACK:
                if ack==state["send"]:state["ack"]=ack
                elif ack!=state["ack"]:raise ValueError("unexpected TCP acknowledgement")
            if data and seq==state["recv"]:
                state["recv"]=advance(seq,len(data));state["in"].write(data)
                if not state["handshake"]:
                    try:state["tls"].do_handshake();state["handshake"]=True
                    except ssl.SSLWantReadError:pass
                if state["handshake"]:
                    while True:
                        try:
                            plain=state["tls"].read(4096)
                            if not plain:break
                            if state["response"]:raise ValueError("more than one request in flow")
                            state["http"].extend(plain)
                        except ssl.SSLWantReadError:break
                        except ssl.SSLZeroReturnError:break
                    response=self._http(state["http"],state["phase"]) if not state["response"] else None
                    if response is not None:
                        for at in range(0,len(response),16384):state["tls"].write(response[at:at+16384])
                        state["response"]=True;self.sent.append(len(response))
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
            elif data:self._send(connection,host_tcp_tls(443,sport,state["send"],state["recv"],ACK))
            if state["response"] and not state["pending"] and state["ack"]==state["send"] and not state["fin"]:
                state["acked"]=True

    def _finish_exchange(self):
        if not self._complete() or not self.drained.is_set() or self._acd_probes!=3:
            self.errors.append("incomplete strict release redirect exchange")
        return {"mode":self.mode,"protocols":["DHCPv4","ARP","DNS","TCP","TLS 1.3 (OpenSSL)","HTTP/1.1"],
            "origins":self.requests,"sni":self.sni,"dns":self.questions,"connections":len(self.states),
            "http_response_bytes":self.sent,"acked":all(s["acked"] for s in self.states.values()),
            "drained":self.drained.is_set(),"acd_probes":self._acd_probes,"acd_announcements":self._acd_announcements}
