#!/usr/bin/env python3
"""Exercise the fixed-role process entry with actual private packet endpoints."""
import errno
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile

ROOT=Path(__file__).resolve().parents[1]
BIN=ROOT/'out/wing-native-pcm-service-host'
ARG='--dunit-private-wing-audio'
MAGIC=0x4d435044
ENV={k:v for k,v in os.environ.items() if k not in ('DUNIT_NET_ROOT','DUNIT_NET_SUPERVISOR','DUNIT_NET_COUNT')}

def socket_pair():
    a,b=socket.socketpair(socket.AF_UNIX,socket.SOCK_SEQPACKET|socket.SOCK_NONBLOCK|socket.SOCK_CLOEXEC)
    assert a.fileno() not in (23,24) and b.fileno() not in (23,24)
    return a,b

def run_case(sink,mode):
    args=[str(BIN),'--test-sink',str(sink),ARG]
    env=ENV.copy(); inherited=[]
    a,b=socket_pair()
    if mode=='bad_argv':args[-1]='--fd'
    if mode=='extra_argv':args+=['extra']
    if mode=='net_env':env['DUNIT_NET_ROOT']='1'
    if mode=='bad_type':
        x,y=os.pipe2(os.O_NONBLOCK|os.O_CLOEXEC)
        os.dup2(x,23,inheritable=True);os.close(x);os.close(y);inherited.append(23)
    elif mode!='missing_fd':
        os.dup2(a.fileno(),23,inheritable=True);inherited.append(23)
    if mode=='extra_fd':
        os.dup2(b.fileno(),24,inheritable=True);inherited.append(24)
    try:
        proc=subprocess.Popen(args,env=env,pass_fds=tuple(inherited),stdout=subprocess.PIPE,stderr=subprocess.PIPE)
    finally:
        for fd in inherited:os.close(fd)
        a.close()
    if mode=='valid':
        b.settimeout(3)
        body=struct.pack('<IHH',48000,2,1)
        assert b.send(struct.pack('<IHHII',MAGIC,1,1,1,len(body))+body)==24
        reply=b.recv(4096)
        assert reply==struct.pack('<IHHII',MAGIC,1,0x8001,1,32)+struct.pack('<IIIIQQ',0,1,8192,0,0,0)
        # Peer EOF, not a synthetic service-success command.
        b.close()
        _,e=proc.communicate(timeout=3);assert proc.returncode==0,e
    else:
        b.close()
        _,e=proc.communicate(timeout=3);assert proc.returncode==2,(mode,proc.returncode,e)
    print('FIXED_STARTUP_HOST_PASS',mode)

with tempfile.TemporaryDirectory(prefix='wing-audio-startup-') as folder:
    sink=Path(folder)/'unused.raw';sink.touch()
    for mode in ('missing_fd','bad_argv','extra_argv','bad_type','extra_fd','net_env','valid'):
        run_case(sink,mode)
    assert sink.stat().st_size==0
print('FIXED_STARTUP_HOST_ALL_PASS 7 cases; no audio device opened')
