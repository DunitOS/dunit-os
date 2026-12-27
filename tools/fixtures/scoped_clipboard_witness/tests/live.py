#!/usr/bin/env python3
"""Ordinary scoped text clipboard between two focused native apps via real QMP."""
from pathlib import Path
import argparse, os, re, sys, time, subprocess, json, hashlib
from PIL import Image

ap=argparse.ArgumentParser()
ap.add_argument("iso",type=Path)
ap.add_argument("out",type=Path)
ap.add_argument("--os",type=Path,required=True,help="DunitOS checkout containing tools/qemu_test.py")
ap.add_argument("--firmware",type=Path,required=True)
args=ap.parse_args()
sys.path.insert(0,str(args.os.resolve()/"tools"))
from qemu_test import Qmp,build_qemu_command

out=args.out.resolve();out.mkdir()
serial=out/"serial.log"
command=build_qemu_command(args.iso.resolve(),False,"tcg","1024",out/"qmp",serial,
    ["-L",str(args.firmware.resolve()),"-nic","none","-smp","2"],qmp_transport="stdio")
colors={"S":(208,101,56),"T":(35,127,169)}
actions=[]
geometry_pattern=re.compile(r"\[CLIP-WITNESS\] geometry ([ST]) id=(\d+) (-?\d+) (-?\d+) (\d+) (\d+) mapped=1")
forbidden=("[CLIP-WITNESS] FAIL","[USER-FAULT]","[PANIC]","application failed:")

def read():
    s=serial.read_text(errors="replace") if serial.exists() else ""
    if any(n in s for n in forbidden):raise RuntimeError("guest reported failure; see serial.log")
    return s
def wait(marker,timeout=12,start=0):
    until=time.monotonic()+timeout
    while time.monotonic()<until:
        if marker in read()[start:]:return
        time.sleep(.1)
    raise RuntimeError(f"missing real marker {marker!r}")
def geometry(name):
    matches=[tuple(map(int,m.groups()[1:])) for m in geometry_pattern.finditer(read()) if m.group(1)==name]
    if not matches:raise RuntimeError(f"no real mapped geometry for {name}")
    id,x,y,w,h=matches[-1]
    return (x,y,w,h)
def stable(name,old=None):
    until=time.monotonic()+15
    while time.monotonic()<until:
        try:
            g=geometry(name)
            if old is None or g!=old:return g
        except RuntimeError:
            pass
        time.sleep(.1)
    raise RuntimeError(f"no mapped/changed geometry for {name}")
def expect_geometry(name,expected):
    until=time.monotonic()+15
    while time.monotonic()<until:
        if geometry(name)==expected:return expected
        time.sleep(.1)
    raise RuntimeError(f"geometry {name} did not reach {expected}; last {geometry(name)}")
def near(pixel,color,tol=22):
    return all(abs(a-b)<=tol for a,b in zip(pixel,color))
def shot(q,name):
    q.screendump(out/f"{name}.ppm")
    image=Image.open(out/f"{name}.ppm").convert("RGB")
    if image.size!=(1920,1080):raise RuntimeError(f"unexpected screen: {image.size}")
    image.save(out/f"{name}.png")
    return image
def visible_point(image,name,rect):
    x,y,w,h=rect
    # Prefer body pixels away from the border and the event badges.
    for yy in range(max(0,y+60),min(image.height,y+h-12),12):
        for xx in range(max(0,x+12),min(image.width,x+w-12),12):
            if all(near(image.getpixel((xx+dx,yy+dy)),colors[name]) for dx,dy in [(0,0),(-3,0),(3,0),(0,-3),(0,3)]):
                return (xx,yy)
    raise RuntimeError(f"{name} has no visible selectable body")
def close_point(image,rect):
    x,y,w,h=rect
    # A traffic-light close control must be visible and genuinely red.
    pts=[]
    for yy in range(max(0,y-32),min(image.height,y)):
        for xx in range(max(0,x),min(image.width,x+45)):
            r,g,b=image.getpixel((xx,yy))
            if r>=180 and g<=125 and b<=125 and r>1.45*g and r>1.45*b:
                pts.append((xx,yy))
    if len(pts)<8:raise RuntimeError("red close button not visible in authenticated title geometry")
    return (round(sum(x for x,y in pts)/len(pts)),round(sum(y for x,y in pts)/len(pts)))
def motion(q,dx,dy):
    while dx or dy:
        x=max(-100,min(100,dx));y=max(-100,min(100,dy))
        events=[{"type":"rel","data":{"axis":a,"value":v}} for a,v in [("x",x),("y",y)] if v]
        reply=q.execute("input-send-event",{"events":events})
        if "error" in reply:raise RuntimeError(reply)
        dx-=x;dy-=y;time.sleep(.04)
def move(q,x,y):
    # Relative PS/2 cursor bounded at the upper-left corner; no synthetic GUI event.
    motion(q,-2400,-2400)
    motion(q,x,y)
    time.sleep(.2)
def button(q,down):
    reply=q.execute("input-send-event",{"events":[{"type":"btn","data":{"button":"left","down":down}}]})
    if "error" in reply:raise RuntimeError(reply)
    time.sleep(.12)
def click(q,point):
    move(q,*point);button(q,True);button(q,False)

def badge(image,rect,color):
    x,y,w,h=rect
    return near(image.getpixel((x+32,y+32)),color,12)
def digest(path):return hashlib.sha256(path.read_bytes()).hexdigest()
with (out/"qemu-stderr.log").open("wb") as err:
    proc=subprocess.Popen(command,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=err)
    q=Qmp(out/"qmp",reader=proc.stdout,writer=proc.stdin)
    try:
        q.connect()
        for name in ("S","T"):wait(f"[CLIP-WITNESS] hello {name} features=496 pid=",80)
        src,dst=stable("S"),stable("T")
        assert src[2:]==(360,220) and dst[2:]==(360,220)
        pids={name:int(re.findall(r"\[CLIP-WITNESS\] hello "+name+r" features=496 pid=(\d+)",read())[-1]) for name in ("S","T")}
        assert pids["S"]!=pids["T"]
        time.sleep(.8);img=shot(q,"both")
        point=visible_point(img,"S",src);offset=len(read());click(q,point);actions.append(["focus-source",point])
        wait("[CLIP-WITNESS] focus S",start=offset)
        q.send_key(["ctrl","c"]);wait("[CLIP-WITNESS] S copied exact UTF8")
        time.sleep(.5);img=shot(q,"source-copied")
        assert badge(img,src,(230,244,160))
        point=visible_point(img,"T",dst);offset=len(read());click(q,point);actions.append(["focus-target",point])
        wait("[CLIP-WITNESS] focus T",start=offset)
        q.send_key(["ctrl","v"]);wait("[CLIP-WITNESS] T pasted exact UTF8")
        time.sleep(.5);img=shot(q,"target-pasted")
        assert badge(img,dst,(253,253,253))
        # Ordinary source close follows genuine user focus and click.
        point=visible_point(img,"S",src);offset=len(read());click(q,point)
        wait("[CLIP-WITNESS] focus S",start=offset)
        time.sleep(.4);img=shot(q,"source-close-ready")
        point=close_point(img,src);click(q,point);actions.append(["close-source",point])
        wait("[CLIP-WITNESS] OK S")
        wait("[GUI-EXIT] app=scoped_clipboard_source kind=0 code=0")
        time.sleep(.5);img=shot(q,"target-survives")
        point=visible_point(img,"T",dst);click(q,point);actions.append(["target-paste-after-source-close",point])
        q.send_key(["ctrl","v"]);wait("[CLIP-WITNESS] T empty after source disconnect")
        time.sleep(.5);img=shot(q,"target-empty")
        assert badge(img,dst,(140,255,129))
        point=close_point(img,dst);click(q,point);actions.append(["close-target",point])
        wait("[CLIP-WITNESS] OK T")
        wait("[GUI-EXIT] app=scoped_clipboard_target kind=0 code=0")
        wait(f"gui_server: reaped client pid={pids['T']}")
        final=read()
        assert f"gui_server: reaped client pid={pids['S']}" in final
        assert final.index("S copied exact UTF8")<final.index("T pasted exact UTF8")<final.index("OK S")<final.index("T empty after source disconnect")<final.index("OK T")
        receipt={"status":"PASS","iso_sha256":digest(args.iso.resolve()),"serial_sha256":digest(serial),
                 "source":src,"target":dst,"pids":pids,"actions":actions,
                 "scope":"Ordinary distinct focused native apps, explicit scoped text clipboard only, local 193-byte refusal, actual Ctrl+C and Ctrl+V exact UTF8, source normal close clears ownership, target second Ctrl+V empty and clean exit. No legacy bridge/host data/MIME/DnD/security claim.",
                 "screenshots":{f.name:digest(f) for f in sorted(out.glob("*.png"))}}
        (out/"receipt.json").write_text(json.dumps(receipt,indent=2)+"\n")
        print("PASS ordinary scoped clipboard source/target copy/paste and owner lifetime",flush=True)
    finally:
        q.quit()
        try:proc.wait(timeout=5)
        except subprocess.TimeoutExpired:proc.terminate();proc.wait()
