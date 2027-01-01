#!/usr/bin/env python3
"""Actual host service process with timed 960-frame private packets; no device claim."""
import os,socket,subprocess,struct,tempfile,time
from pathlib import Path
R=Path(__file__).resolve().parents[1];magic=0x4d435044
ENV={k:v for k,v in os.environ.items() if k not in ('DUNIT_NET_ROOT','DUNIT_NET_SUPERVISOR','DUNIT_NET_COUNT')}
with tempfile.TemporaryDirectory(prefix='wing-audio-paced-') as d:
 p=Path(d)/'pcm.raw';p.touch();a,b=socket.socketpair(socket.AF_UNIX,socket.SOCK_SEQPACKET|socket.SOCK_NONBLOCK|socket.SOCK_CLOEXEC)
 assert a.fileno()!=23 and b.fileno()!=23;os.dup2(a.fileno(),23,inheritable=True)
 try:child=subprocess.Popen([str(R/'out/wing-native-pcm-service-host'),'--test-sink',str(p),'--dunit-private-wing-audio'],env=ENV,pass_fds=(23,),stdout=subprocess.PIPE,stderr=subprocess.PIPE)
 finally:os.close(23);a.close()
 b.settimeout(4);seq=0
 def request(op,body=b''):
  global seq
  seq+=1;packet=struct.pack('<IHHII',magic,1,op,seq,len(body))+body;assert b.send(packet)==len(packet);reply=b.recv(4096)
  assert len(reply)==48 and struct.unpack('<IHHII',reply[:16])==(magic,1,op|0x8000,seq,32)
  return struct.unpack('<IIIIQQ',reply[16:])
 try:
  assert request(1,struct.pack('<IHH',48000,2,1))[:3]==(0,1,8192);assert request(3)[:2]==(0,2)
  exp=bytearray();start=time.monotonic()
  for k in range(12):
   while True:
    status=request(8);assert status[0]==0 and status[1]==2
    if status[2]>=960:break
    assert time.monotonic()-start<10;time.sleep(.005)
   frames=b''.join(struct.pack('<hh',k*960+j+1,-(k*960+j+1)) for j in range(960));assert request(2,frames)[0]==0;exp.extend(frames);time.sleep(.020)
  assert request(7)[0]==0
  deadline=time.monotonic()+10
  while True:
   reply=request(8);assert reply[0]==0 and reply[1] in (4,5)
   if reply[1]==5:break
   assert time.monotonic()<deadline;time.sleep(.005)
  assert reply[4]==11520
  b.close();_,e=child.communicate(timeout=3);assert child.returncode==0,e
  data=p.read_bytes();assert data==exp,(len(data),len(exp));print('PCM_PACED_HOST_PASS 12 timed packets, exact 11520 stereo frames, no inserted zeros, real private process drain')
 finally:
  b.close()
  if child.poll() is None:child.kill();child.wait()
