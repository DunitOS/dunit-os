"""Developer-only sourceware transport through the configured HTTPS proxy.

This never selects an arbitrary outbound host: the sole approved source is
sourceware.org:443. The guest negotiates TLS itself through CONNECT. Any
locally configured interception CA is test-only, never a production root.
"""
from __future__ import annotations

import os
from pathlib import Path
import select
import socket
from threading import Event
from urllib.parse import urlsplit

from net_pbc_https_transport import PbcHttpsPeer
from net_dhcp_transport import NetDhcpPeer, ARP, IPV4, BROADCAST_MAC
from net_dns_transport import DNS_PORT, host_udp, parse_tcp, parse_udp
from net_live_transport import ACK, FIN, PSH, SYN, advance, dns_answer
from net_static_transport import arp, ethernet
from net_test_transport import GUEST_MAC, HOST_MAC
from net_https_transport import GUEST,DNS_HOST,HTTPS_HOST,host_tcp_tls,MSS,RST

HOST='sourceware.org'
QUESTION=b'\x0asourceware\x03org\x00\x00\x01\x00\x01'
MAX_PENDING=128*1024


def connect_proxy():
    url=urlsplit(os.environ.get('HTTPS_PROXY') or os.environ.get('https_proxy') or '')
    if url.scheme!='http' or not url.hostname or not url.port or url.username or url.password or url.path not in ('','/'):
        raise ValueError('configured unauthenticated HTTPS proxy is required for this developer fixture')
    stream=socket.create_connection((url.hostname,url.port),timeout=10)
    try:
        stream.sendall(f'CONNECT {HOST}:443 HTTP/1.1\r\nHost: {HOST}:443\r\nProxy-Connection: keep-alive\r\n\r\n'.encode())
        response=bytearray()
        while b'\r\n\r\n' not in response:
            data=stream.recv(2048)
            if not data or len(response)+len(data)>8192:raise ValueError('bounded proxy CONNECT response required')
            response.extend(data)
        head,tail=response.split(b'\r\n\r\n',1)
        first=head.split(b'\r\n',1)[0].split(b' ',2)
        if len(first)<2 or first[0] not in (b'HTTP/1.0',b'HTTP/1.1') or first[1]!=b'200' or tail:
            raise ValueError('configured proxy refused exact sourceware CONNECT')
        stream.settimeout(2)
        return stream
    except BaseException:
        stream.close();raise


class SourcewareProxyPeer(PbcHttpsPeer):
    def __init__(self,workdir:Path):
        NetDhcpPeer.__init__(self,workdir)
        self.mode='source-public';self._wire_stages=set();self.complete=Event();self._payload_sent=0;self._firmware_preboot=0
        self._guest_bytes=0;self._server_bytes=0

    def wait_complete(self,timeout):
        required={'dhcp','dns','proxy_connect','server_stream_acked','guest_fin'}
        return self.complete.wait(timeout) and required<=self._wire_stages

    def _serve(self,connection):
        state=None;upstream=None;host_isn=0x64000000
        try:
            while not self._stop.is_set():
                inputs=[connection]
                if upstream is not None and not state['eof'] and len(state['pending'])<MAX_PENDING:
                    inputs.append(upstream)
                readable,_,_=select.select(inputs,[],[],0.1)
                if upstream is not None and upstream in readable:
                    part=upstream.recv(min(16384,MAX_PENDING-len(state['pending'])))
                    if part:state['pending'].extend(part);self._server_bytes+=len(part)
                    else:state['eof']=True
                if connection in readable:
                    frame=self._receive(connection);eth=frame[12:14]
                    if eth==ARP:
                        if frame==ethernet(BROADCAST_MAC,GUEST_MAC,ARP,arp(1,GUEST_MAC,GUEST,bytes(6),GUEST)):
                            self._acd_announcements+=1
                        else:
                            for address in (DNS_HOST,HTTPS_HOST):
                                if frame==ethernet(BROADCAST_MAC,GUEST_MAC,ARP,arp(1,GUEST_MAC,GUEST,bytes(6),address)):
                                    self._send(connection,ethernet(GUEST_MAC,HOST_MAC,ARP,arp(2,HOST_MAC,address,GUEST_MAC,GUEST)));break
                    elif eth==IPV4 and frame[23]==17:
                        dst,sport,dport,dns=parse_udp(frame)
                        if dst!=DNS_HOST or dport!=DNS_PORT or QUESTION not in dns:raise ValueError('unexpected source DNS request')
                        self._send(connection,host_udp(DNS_HOST,DNS_PORT,sport,dns_answer(dns,QUESTION,2,False)));self._wire_stages.add('dns')
                    elif eth==IPV4 and frame[23]==6:
                        dst,sport,dport,seq,ack,flags,data=parse_tcp(frame)
                        if dst!=HTTPS_HOST or dport!=443:raise ValueError('unexpected source TCP endpoint')
                        if flags&SYN:
                            if state is not None:
                                if sport==state['sport'] and seq==state['client_isn'] and self._guest_bytes==0:
                                    self._send(connection,host_tcp_tls(443,sport,host_isn,state['recv'],SYN|ACK));continue
                                raise ValueError(f'distinct second source TCP connection port={sport} previous={state["sport"]} guest-bytes={self._guest_bytes}')
                            upstream=connect_proxy();self._wire_stages.add('proxy_connect')
                            state={'sport':sport,'client_isn':seq,'recv':advance(seq,1),'send':advance(host_isn,1),'ack':host_isn,'pending':bytearray(),'eof':False,'fin':False,'guest_fin':False}
                            self._send(connection,host_tcp_tls(443,sport,host_isn,state['recv'],SYN|ACK));continue
                        if state is None or sport!=state['sport']:raise ValueError('unexpected source TCP flow')
                        if flags&RST:
                            if 'server_stream_acked' not in self._wire_stages:raise ValueError('source TCP reset before complete response')
                            continue
                        if flags&ACK:
                            if ack==state['send']:state['ack']=ack
                            elif ack!=state['ack']:raise ValueError('unexpected source TCP acknowledgement')
                        if data and seq==state['recv']:
                            upstream.sendall(data);self._guest_bytes+=len(data);state['recv']=advance(seq,len(data))
                        if flags&FIN and advance(seq,len(data))==state['recv']:
                            state['recv']=advance(state['recv'],1);state['guest_fin']=True;self._wire_stages.add('guest_fin')
                            try:upstream.shutdown(socket.SHUT_WR)
                            except OSError:pass
                        if data or flags&FIN:self._send(connection,host_tcp_tls(443,sport,state['send'],state['recv'],ACK))
                if state is None:continue
                if state['pending'] and state['ack']==state['send']:
                    chunk=bytes(state['pending'][:MSS]);del state['pending'][:len(chunk)]
                    self._send(connection,host_tcp_tls(443,state['sport'],state['send'],state['recv'],PSH|ACK,chunk));state['send']=advance(state['send'],len(chunk))
                elif not state['pending'] and state['ack']==state['send'] and state['guest_fin']:
                    if self._server_bytes<810029:raise ValueError('source encrypted response too short')
                    self._wire_stages.add('server_stream_acked')
                    if not state['fin']:
                        self._send(connection,host_tcp_tls(443,state['sport'],state['send'],state['recv'],FIN|ACK));state['send']=advance(state['send'],1);state['fin']=True
                    if self._acd_announcements==2:
                        self.complete.set();self._stop.wait();return
        finally:
            if upstream is not None:upstream.close()

    def _finish_exchange(self):
        required={'dhcp','dns','proxy_connect','server_stream_acked','guest_fin'}
        if not required<=self._wire_stages or self._acd_probes!=3 or self._acd_announcements!=2:
            self.errors.append('incomplete external source proxy stream')
        return {'protocols':['DHCPv4','ARP','DNS','TCP','configured HTTPS CONNECT','guest TLS stream'],
                'stages':sorted(self._wire_stages),'mode':self.mode,'external_host':HOST,
                'encrypted_server_bytes':self._server_bytes,'encrypted_guest_bytes':self._guest_bytes,
                'acd_probes':self._acd_probes,'acd_announcements':self._acd_announcements,'firmware_preboot':self._firmware_preboot}
