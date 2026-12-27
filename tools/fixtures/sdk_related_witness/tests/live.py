#!/usr/bin/env python3
"""Ordinary parent/title drag, popup click and scoped dismissal via real QMP."""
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
colors={"P":(224,80,48),"C":(25,143,188),"T":(90,171,98)}
actions=[]
geometry_pattern=re.compile(r"\[RELATED-WITNESS\] geometry ([PCT]) id=(\d+) (-?\d+) (-?\d+) (\d+) (\d+) mapped=1")
forbidden=("[RELATED-WITNESS] FAIL","[USER-FAULT]","[PANIC]","application failed:")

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
def focus_body(q,name,image,label):
    point=visible_point(image,name,geometry(name))
    offset=len(read())
    click(q,point)
    actions.append([label,name,point])
    wait(f"[RELATED-WITNESS] focus {name}",start=offset)
def badge(image,rect,offset,color):
    x,y,w,h=rect
    return near(image.getpixel((x+offset,y+32)),color,12)
def digest(path):return hashlib.sha256(path.read_bytes()).hexdigest()

with (out/"qemu-stderr.log").open("wb") as err:
    proc=subprocess.Popen(command,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=err)
    q=Qmp(out/"qmp",reader=proc.stdout,writer=proc.stdin)
    try:
        q.connect()
        wait("[RELATED-WITNESS] hello exact features=112 pid=",80)
        wait("[SDK-RELATED] child-first local parent destroy refused",20)
        wait("[RELATED-WITNESS] both parent=",20)
        parent,popup=stable("P"),stable("C")
        assert popup==(parent[0]+96,parent[1]+70,220,130)
        assert parent[2:]==(440,300)
        time.sleep(.8);first=shot(q,"parent-popup")
        visible_point(first,"P",parent);visible_point(first,"C",popup)
        # Ordinary parent title drag, outside the popup; related policy permits
        # the parent title drag without dismissing the popup. Exact actual
        # measured child geometry must follow the parent content origin.
        title=(parent[0]+parent[2]//2,parent[1]-16)
        delta=(120,70)
        move(q,*title);button(q,True);motion(q,*delta);button(q,False)
        actions.append(["parent-title-drag",title,list(delta)])
        p2=expect_geometry("P",(parent[0]+delta[0],parent[1]+delta[1],440,300))
        c2=expect_geometry("C",(p2[0]+96,p2[1]+70,220,130))
        wait("[RELATED-WITNESS] popup followed parent")
        time.sleep(.6);moved=shot(q,"parent-popup-moved")
        visible_point(moved,"P",p2);point=visible_point(moved,"C",c2)
        click(q,point);actions.append(["popup-click",point])
        wait("[RELATED-WITNESS] click C")
        q.send_key(["b"]);wait("[RELATED-WITNESS] key C usage=5")
        time.sleep(.5);popup_input=shot(q,"popup-input")
        assert badge(popup_input,c2,32,(230,244,160))
        assert badge(popup_input,c2,68,(253,253,253))
        # First outside close is politely refused. The popup must still be
        # visibly mapped, respond to a new actual click/key D and repaint.
        point=visible_point(popup_input,"P",p2)
        assert not(c2[0]<=point[0]<c2[0]+c2[2] and c2[1]<=point[1]<c2[1]+c2[3])
        click(q,point);actions.append(["outside-refused",point])
        wait("[RELATED-EXT] popup advisory close refused")
        time.sleep(.6);refused=shot(q,"popup-close-refused")
        assert "[RELATED-WITNESS] closed C" not in read()
        assert "[RELATED-WITNESS] click P" not in read()
        point=visible_point(refused,"C",c2);click(q,point);q.send_key(["d"])
        wait("[RELATED-EXT] popup responsive after refusal")
        time.sleep(.6);respond=shot(q,"popup-refusal-input")
        assert badge(respond,c2,104,(140,255,129))
        # Second outside press: scoped child close, no parent input until a
        # separate deliberate parent click after child destruction.
        point=visible_point(respond,"P",p2);click(q,point);actions.append(["outside-dismissal",point])
        wait("[RELATED-WITNESS] scoped popup dismissal")
        wait("[RELATED-WITNESS] closed C")
        time.sleep(.6);one=shot(q,"parent-survives")
        if "[GUI-EXIT] app=sdk_related_witness" in read():raise RuntimeError("popup close ended process")
        assert "[RELATED-WITNESS] click P" not in read(),"outside dismissal press leaked to parent"
        point=visible_point(one,"P",p2);click(q,point);q.send_key(["a"])
        actions.append(["post-dismissal-parent-click",point])
        wait("[RELATED-WITNESS] key P usage=4")
        wait("[RELATED-EXT] transient mapped request parent=")
        t=expect_geometry("T",(p2[0]+100,p2[1]+100,240,150))
        time.sleep(.6);transient_first=shot(q,"parent-transient")
        assert badge(transient_first,p2,32,(230,244,160))
        assert badge(transient_first,p2,68,(253,253,253))
        visible_point(transient_first,"T",t)
        # Second related role: decorated transient remains linked to parent
        # during another real title drag, but ordinary parent click is not modal.
        title=(p2[0]+p2[2]//2,p2[1]-16);delta2=(-80,60)
        move(q,*title);button(q,True);motion(q,*delta2);button(q,False)
        actions.append(["parent-title-drag-transient",title,list(delta2)])
        p3=expect_geometry("P",(p2[0]+delta2[0],p2[1]+delta2[1],440,300))
        t2=expect_geometry("T",(p3[0]+100,p3[1]+100,240,150))
        wait("[RELATED-EXT] transient followed parent")
        time.sleep(.6);transient_moved=shot(q,"parent-transient-moved")
        point=visible_point(transient_moved,"P",p3);click(q,point)
        wait("[RELATED-EXT] ordinary parent click while transient mapped")
        time.sleep(.6);nonmodal=shot(q,"transient-outside-parent-input")
        assert "[RELATED-WITNESS] closed T" not in read()
        visible_point(nonmodal,"T",t2)
        point=visible_point(nonmodal,"T",t2);click(q,point);q.send_key(["t"])
        wait("[RELATED-WITNESS] key T usage=23")
        time.sleep(.5);transient_input=shot(q,"transient-input")
        assert badge(transient_input,t2,32,(230,244,160))
        assert badge(transient_input,t2,68,(253,253,253))
        point=close_point(transient_input,t2);click(q,point)
        wait("[RELATED-EXT] scoped transient close")
        wait("[RELATED-WITNESS] closed T")
        time.sleep(.6);parent_only=shot(q,"parent-survives-transient")
        point=visible_point(parent_only,"P",p3);click(q,point);q.send_key(["e"])
        wait("[RELATED-EXT] parent responsive after transient close")
        time.sleep(.5);responded=shot(q,"parent-final-input")
        assert badge(responded,p3,104,(140,255,129))
        point=close_point(responded,p3);click(q,point);actions.append(["parent-close",point])
        wait("[RELATED-EXT] OK popup refusal and decorated transient nonmodal scoped close")
        wait("[RELATED-WITNESS] OK parent move popup follow input scoped dismissal child first parent survives")
        wait("[GUI-EXIT] app=sdk_related_witness kind=0 code=0")
        wait("gui_server: reaped client")
        time.sleep(.6);shot(q,"closed")
        final=read()
        targets=re.findall(r"\[RELATED-WITNESS\] click ([PCT]) id=",final)
        if targets!=["C","C","P","P","T","P"]:raise RuntimeError(f"incorrect click targeting {targets}")
        expected=["[RELATED-WITNESS] popup followed parent","[RELATED-WITNESS] click C","[RELATED-WITNESS] key C usage=5",
                  "[RELATED-EXT] popup advisory close refused","[RELATED-EXT] popup responsive after refusal",
                  "[RELATED-WITNESS] scoped popup dismissal","[RELATED-WITNESS] closed C","[RELATED-WITNESS] click P",
                  "[RELATED-WITNESS] key P usage=4","[RELATED-EXT] transient mapped request",
                  "[RELATED-EXT] transient followed parent","[RELATED-EXT] ordinary parent click while transient mapped",
                  "[RELATED-WITNESS] key T usage=23","[RELATED-EXT] scoped transient close","[RELATED-WITNESS] closed T",
                  "[RELATED-EXT] parent responsive after transient close","[RELATED-WITNESS] closed P",
                  "[RELATED-WITNESS] OK parent move popup follow input scoped dismissal child first parent survives"]
        indexes=[final.index(m) for m in expected]
        if indexes!=sorted(indexes):raise RuntimeError("out-of-order popup lifecycle")
        receipt={"status":"PASS","iso_sha256":digest(args.iso.resolve()),"serial_sha256":digest(serial),
                 "initial_parent":parent,"initial_popup":popup,"moved_parent":p2,"moved_popup":c2,"initial_transient":t,"moved_transient":t2,"parent_after_transient_move":p3,"actions":actions,
                 "screenshots":{p.name:digest(p) for p in sorted(out.glob("*.png"))}}
        (out/"receipt.json").write_text(json.dumps(receipt,indent=2)+"\n")
        print("PASS native popup refusal anchor and decorated nonmodal transient",flush=True)
    finally:
        q.quit()
        try:proc.wait(timeout=5)
        except subprocess.TimeoutExpired:proc.terminate();proc.wait()
