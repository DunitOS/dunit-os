#!/usr/bin/env python3
"""Exercise only ordinary DWM user input, with real QMP screenshots/IPC markers."""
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
colors={"A":(224,80,48),"B":(25,143,188)}
actions=[]
geometry_pattern=re.compile(r"\[MULTI-WITNESS\] geometry ([AB]) id=(\d+) (-?\d+) (-?\d+) (\d+) (\d+) mapped=1")
forbidden=("[MULTI-WITNESS] FAIL","[USER-FAULT]","[PANIC]","application failed:")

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
            if old is None or g[2:]!=old[2:]:return g
        except RuntimeError:
            pass
        time.sleep(.1)
    raise RuntimeError(f"no mapped/changed geometry for {name}")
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
def button(q,down,kind="left"):
    reply=q.execute("input-send-event",{"events":[{"type":"btn","data":{"button":kind,"down":down}}]})
    if "error" in reply:raise RuntimeError(reply)
    time.sleep(.12)
def click(q,point):
    move(q,*point);button(q,True);button(q,False)
def focus_body(q,name,image,label):
    point=visible_point(image,name,geometry(name))
    offset=len(read())
    click(q,point)
    actions.append([label,name,point])
    wait(f"[MULTI-WITNESS] focus {name}",start=offset)
def badge(image,rect,offset,color):
    x,y,w,h=rect
    return near(image.getpixel((x+offset,y+32)),color,12)
def digest(path):return hashlib.sha256(path.read_bytes()).hexdigest()

with (out/"qemu-stderr.log").open("wb") as err:
    proc=subprocess.Popen(command,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=err)
    q=Qmp(out/"qmp",reader=proc.stdout,writer=proc.stdin)
    try:
        q.connect()
        wait("[MULTI-WITNESS] hello exact features=32 pid=",80)
        wait("[MULTI-WITNESS] both id_a=",20)
        a,b=stable("A"),stable("B")
        # Must have distinct measured positions and two visible body regions.
        if a==b:raise RuntimeError("two surfaces received identical geometry")
        time.sleep(.8)
        first=shot(q,"both")
        visible_point(first,"A",a);visible_point(first,"B",b)
        focus_body(q,"A",first,"click")
        wait("[MULTI-WITNESS] click A")
        q.send_key(["a"]);wait("[MULTI-WITNESS] key A usage=4")
        time.sleep(.5);after_a=shot(q,"a-input")
        assert badge(after_a,geometry("A"),32,(230,244,160))
        assert badge(after_a,geometry("A"),68,(253,253,253))
        focus_body(q,"B",after_a,"click")
        wait("[MULTI-WITNESS] click B")
        q.send_key(["b"]);wait("[MULTI-WITNESS] key B usage=5")
        time.sleep(.5);after_b=shot(q,"b-input")
        assert badge(after_b,geometry("B"),32,(230,244,160))
        assert badge(after_b,geometry("B"),68,(253,253,253))
        # Raise A, then drag its actual bottom-right grip by a single relative
        # input sample. Require real changed configure and repainted geometry.
        focus_body(q,"A",after_b,"raise")
        time.sleep(.5)
        old_a=geometry("A");old_b=geometry("B")
        x,y,w,h=old_a
        resize_point=(x+w-2,y+h-2)
        move(q,*resize_point);button(q,True);motion(q,64,48);button(q,False)
        actions.append(["resize","A",resize_point,[64,48]])
        wait("[MULTI-WITNESS] resize A")
        a=stable("A",old_a)
        if geometry("B")[2:] != old_b[2:]:raise RuntimeError("sibling resized unexpectedly")
        time.sleep(.6);resized=shot(q,"a-resized")
        visible_point(resized,"A",a)
        if not badge(resized,a,68,(253,253,253)):raise RuntimeError("A input state lost during resize")
        # Ordinary right press on A and drag into an exposed body of B.
        start_point=visible_point(resized,"A",a)
        end_point=visible_point(resized,"B",geometry("B"))
        if a[0]<=end_point[0]<a[0]+a[2] and a[1]<=end_point[1]<a[1]+a[3]:
            raise RuntimeError("right drag endpoint is not outside A")
        expected_local=((end_point[0]-a[0])*256,(end_point[1]-a[1])*256)
        move(q,*start_point);button(q,True,"right")
        wait("[MULTI-REVIEW] right-down A")
        motion(q,end_point[0]-start_point[0],end_point[1]-start_point[1]);time.sleep(.4)
        button(q,False,"right")
        wait(f"[MULTI-REVIEW] right-up A x={expected_local[0]} y={expected_local[1]}")
        actions.append(["right-grab","A",start_point,end_point,list(expected_local)])
        dragged=shot(q,"right-grab-released")
        visible_point(dragged,"A",a);visible_point(dragged,"B",geometry("B"))
        # Red close is advisory. First request is intentionally refused, and A
        # must remain mapped and answer actual click/type/paint before retry.
        point=close_point(dragged,a);click(q,point);actions.append(["close-refused","A",point])
        wait("[MULTI-REVIEW] A advisory close refused")
        time.sleep(.6);refused=shot(q,"a-close-refused")
        if "[MULTI-WITNESS] closed A" in read():raise RuntimeError("first close actually destroyed A")
        point=visible_point(refused,"A",a);click(q,point);q.send_key(["d"])
        wait("[MULTI-REVIEW] A responsive after refusal usage=7")
        time.sleep(.5);responded=shot(q,"a-after-refusal-input")
        if not badge(responded,a,140,(249,219,103)):raise RuntimeError("A did not paint after refusing close")
        point=close_point(responded,a);click(q,point);actions.append(["close","A",point])
        wait("[MULTI-WITNESS] closed A")
        time.sleep(.6);one=shot(q,"b-survives")
        b=geometry("B")
        point=visible_point(one,"B",b)
        if "[GUI-EXIT] app=multi_surface_witness" in read():raise RuntimeError("process exited when one surface closed")
        click(q,point);q.send_key(["c"]);wait("[MULTI-WITNESS] survivor B usage=6")
        time.sleep(.5);survivor=shot(q,"b-after-close-input")
        if not badge(survivor,b,104,(140,255,129)):raise RuntimeError("B did not paint after sibling close")
        point=close_point(survivor,b);click(q,point);actions.append(["close","B",point])
        wait("[MULTI-REVIEW] OK right-grab local motion and advisory close refusal")
        wait("[MULTI-WITNESS] OK distinct top-level focus input resize scoped close")
        wait("[GUI-EXIT] app=multi_surface_witness kind=0 code=0")
        wait("gui_server: reaped client")
        time.sleep(.6);shot(q,"closed")
        final=read()
        # Explicitly disallow any successful key delivery to a different
        # surface from the expected ordinary test sequence (fixture only records
        # the two requested keys and survivor, no invented key strings).
        pointer_targets=re.findall(r"\[MULTI-WITNESS\] pointer-down ([AB]) id=",final)
        if pointer_targets!=["A","B","A","A","B"]:raise RuntimeError(f"incorrect pointer targeting {pointer_targets}")
        expected=["[MULTI-WITNESS] key A usage=4","[MULTI-WITNESS] key B usage=5",
                  "[MULTI-WITNESS] resize A","[MULTI-REVIEW] right-down A",
                  f"[MULTI-REVIEW] right-up A x={expected_local[0]} y={expected_local[1]}",
                  "[MULTI-REVIEW] A advisory close refused","[MULTI-REVIEW] A responsive after refusal usage=7","[MULTI-WITNESS] closed A",
                  "[MULTI-WITNESS] survivor B usage=6","[MULTI-WITNESS] closed B",
                  "[MULTI-WITNESS] OK distinct top-level focus input resize scoped close"]
        indexes=[final.index(m) for m in expected]
        if indexes!=sorted(indexes):raise RuntimeError("out-of-order lifecycle")
        receipt={"status":"PASS","iso_sha256":digest(args.iso.resolve()),"serial_sha256":digest(serial),
                 "initial_a":old_a,"initial_b":old_b,"resized_a":a,"actions":actions,
                 "right_grab":{"origin":start_point,"outside_endpoint":end_point,"expected_local_24_8":expected_local},
                 "advisory_close_refusal":"actual A click/type/redraw before second accepted close",
                 "screenshots":{p.name:digest(p) for p in sorted(out.glob("*.png"))}}
        (out/"receipt.json").write_text(json.dumps(receipt,indent=2)+"\n")
        print("PASS ordinary native two-toplevel input resize right grab refused close scoped close",flush=True)
    finally:
        q.quit()
        try:proc.wait(timeout=5)
        except subprocess.TimeoutExpired:proc.terminate();proc.wait()
