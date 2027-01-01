"""Independent OS-only observer: genuine kernel waits and separately matched role identities."""
import sys,re,json,hashlib
from pathlib import Path
from collections import Counter
p=Path(sys.argv[1]);mode=p.name;assert mode in ('swap','noswap')
is_swap=mode=='swap'
s=(p/'guest/qemu-serial.full.log').read_text(errors='strict').replace('\r','');h=(p/'harness.log').read_text()
def one(rx):
 x=list(re.finditer(rx,s,re.M)); assert len(x)==1,(rx,len(x));return x[0]
def marker(t):return one(re.escape(t))
def sha(f):return hashlib.sha256(f.read_bytes()).hexdigest()
markers=json.loads((p/'markers.json').read_text())
for item in markers['required']:assert item in s,('missing',item)
for item in markers['forbidden']:assert item not in s,('forbidden',item)
assert 'Result    : OK (completed)' in h and 'Markers   : OK' in h
ids={};ids['dwm']=int(one(r'actual sealed DWM child started pid=(\d+)')[1]);ids['ui']=int(one(r'authenticated actual DWM-owned UI child pid=(\d+)')[1]);ids['audio']=int(one(r'WING-AUDIO: actual fixed two-peer service pid=(\d+)')[1]);ids['web']=int(one(r'WING_PAIR_FIXTURE actual role=2 core=101 pid=(\d+)')[1]);ids['network']=int(one(r'WING_PAIR_FIXTURE actual role=3 core=102 pid=(\d+)')[1])
if is_swap:ids['replacement']=int(one(r'WING_PAIR_FIXTURE actual role=2 core=103 pid=(\d+)')[1])
assert min(ids.values())>1 and len(set(ids.values()))==len(ids)
assert len(re.findall(r'WING_PAIR_FIXTURE actual role=',s))==2+int(is_swap)
assert marker('WING-AUDIO: actual fixed two-peer service pid=').start()<marker('WING_PAIR_FIXTURE original real PCM HELLO').start()
grant=marker('two actual auxiliary children started; scope=2 delivered only to NetworkProcess role');ack=marker('authentic Network role ACK; selected children ready')
assert grant.start()<ack.start()
ready=marker('WING_GRACE_FIXTURE authenticated READY matched both actual STARTED PIDs')
ret=marker('authenticated RETIRED sent');ackret=marker('actual zero-status RETIRED received');end=marker('private endpoints closed (UI actual DWM reap report)')
assert ready.start()<ret.start()<ackret.start()<end.start()
times={}
for name,label in {'web':'Web','replacement':'WebReplacement','network':'Network','audio':'Audio','ui':None}.items():
 if name not in ids:continue
 pid=ids[name]
 exited=one(rf'^\[PROCESS-RUN\] exited pid={pid} code=0$');waited=one(rf'^\[WAIT\] pid={pid} kind=0 code=0$')
 obs=marker(f'WING-COHORT: reaped role={label} kind=0 code=0') if label else marker(f'authenticated actual DWM UI reap pid={pid} kind=0 code=0; window and connection closed')
 assert exited.start()<waited.start()<obs.start(),(pid,'actual exit/wait pair');times[name]=obs.start()
 if name=='ui':assert ackret.start()<waited.start()<end.start()
 else:assert waited.start()<ret.start()
 if name!='web' or not is_swap:assert ready.start()<waited.start()
assert len(re.findall('WING_COHORT_FIXTURE WEB own two typed endpoints, network denied',s))==1+int(is_swap)
if is_swap:
 arr=(ids['web'],ids['replacement'],ids['network'])
 for rx in [r'replacement actual old=(\d+) new=(\d+) network=(\d+)',r'replacement old actual wait kind=0 code=0 old=(\d+) new=(\d+) network=(\d+)']:
  assert tuple(map(int,one(rx).groups()))==arr
 assert times['web']<marker('WING_PAIR_FIXTURE replacement real PCM STATUS after old wait').start()<ready.start()<times['audio']
else:assert 'replacement actual old=' not in s and marker('WING_PAIR_FIXTURE original real PCM STATUS').start()<ready.start()<times['audio']
# QMP captures fixed native test window controls, never web-page evidence.
def regions(file):
 b=file.read_bytes();m=re.match(rb'P6\s+(\d+)\s+(\d+)\s+255\s',b);assert m
 w,height=map(int,m.groups());data=b[m.end():];assert len(data)==w*height*3
 out={}
 for name,v in [('left',bytes.fromhex('176c9c')),('right',bytes.fromhex('eb9a24'))]:
  start=0;n=0;l=w;r=-1;top=height;bottom=-1
  while True:
   idx=data.find(v,start)
   if idx<0:break
   start=idx+3 if idx%3==0 else idx+1
   if idx%3:continue
   x=(idx//3)%w;y=(idx//3)//w;n+=1;l=min(l,x);r=max(r,x);top=min(top,y);bottom=max(bottom,y)
  out[name]=[n,l,top,r,bottom]
 return out
on=regions(p/'mapped.ppm');off=regions(p/'closed.ppm');a,b=on.values()
assert min(a[0],b[0])>=5000 and a[3]<b[1]<=a[3]+4 and abs(a[2]-b[2])<=4 and abs(a[4]-b[4])<=4
assert max(v[0] for v in off.values())<500
print(json.dumps(dict(profile='Current DunitOS native controlled role lifecycle; no WebKit, public network or playback claim',mode=mode,actual_pids=ids,actual_zero_waits=list(times),grant_count=1,genuine_pcm_control='HELLO + STATUS / each actual Web fd23',sha256={n:sha(p/n) for n in ('guest/qemu-serial.full.log','controlled.iso','mapped.ppm','closed.ppm','markers.json','overlay.sha256')},mapped=on,closed=off),indent=2))
