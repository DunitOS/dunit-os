#!/usr/bin/env python3
"""Ordinary legacy single-surface title-only metadata repaint proof."""
from pathlib import Path
import argparse,sys,time,subprocess,json,hashlib
import numpy as np
from PIL import Image,ImageChops
ap=argparse.ArgumentParser()
ap.add_argument("iso",type=Path);ap.add_argument("out",type=Path)
ap.add_argument("--os",type=Path,required=True);ap.add_argument("--firmware",type=Path,required=True)
args=ap.parse_args();sys.path.insert(0,str(args.os.resolve()/"tools"))
from qemu_test import Qmp,build_qemu_command
out=args.out.resolve();out.mkdir();serial=out/"serial.log"
command=build_qemu_command(args.iso.resolve(),False,"tcg","1024",out/"qmp",serial,
    ["-L",str(args.firmware.resolve()),"-nic","none","-smp","2"],qmp_transport="stdio")
def read():
    s=serial.read_text(errors="replace") if serial.exists() else ""
    if any(n in s for n in ("[LEGACY-TITLE] FAIL","[PANIC]","[USER-FAULT]")):raise RuntimeError("guest failure")
    return s
def wait(marker,timeout=20):
    end=time.monotonic()+timeout
    while time.monotonic()<end:
        if marker in read():return
        time.sleep(.1)
    raise RuntimeError(f"missing marker {marker}")
def shot(q,name):
    q.screendump(out/f"{name}.ppm")
    image=Image.open(out/f"{name}.ppm").convert("RGB")
    image.save(out/f"{name}.png")
    return image
def bounds(image):
    a=np.asarray(image);ys,xs=np.where(np.all(a==np.array([49,93,185]),axis=2))
    if len(xs)==0:raise RuntimeError("ordinary client content not visible")
    rect=(int(xs.min()),int(ys.min()),int(xs.max())+1,int(ys.max())+1)
    assert (rect[2]-rect[0],rect[3]-rect[1])==(440,260),rect
    return rect
def distance(a,b):
    return int(np.count_nonzero(np.any(np.asarray(a)!=np.asarray(b),axis=2)))
def digest(path):return hashlib.sha256(path.read_bytes()).hexdigest()
markers=["ready initial manifest fallback","title changed I without commit","title changed W without commit","title cleared fallback without commit"]
names=["manifest-initial","title-i","title-w","manifest-restored"]
with (out/"qemu-stderr.log").open("wb") as err:
    proc=subprocess.Popen(command,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=err)
    q=Qmp(out/"qmp",reader=proc.stdout,writer=proc.stdin)
    try:
        q.connect();wait("[LEGACY-TITLE] hello exact features=0 pid=",80)
        rect=None;chrome=[];content=[]
        for i,(marker,name) in enumerate(zip(markers,names)):
            wait("[LEGACY-TITLE] "+marker);time.sleep(.8)
            if i+1<len(markers):assert "[LEGACY-TITLE] "+markers[i+1] not in read(),"guest advanced before screenshot"
            image=shot(q,name)
            r=bounds(image)
            if rect is None:rect=r
            assert rect==r,"title changed geometry"
            x,y,x2,y2=r
            chrome.append(image.crop((x+90,y-28,x2-10,y-4)))
            content.append(image.crop((x+2,y+2,x2-2,y2-2)))
            chrome[-1].save(out/f"{name}-title.png")
        assert all(distance(content[0],part)==0 for part in content[1:]),"content pixels changed"
        changes=[distance(chrome[0],chrome[1]),distance(chrome[1],chrome[2]),distance(chrome[2],chrome[3])]
        assert all(n>10 for n in changes),changes
        assert distance(chrome[0],chrome[3])==0,"empty did not restore exact manifest title"
        wait("[LEGACY-TITLE] OK single legacy surface")
        wait("[GUI-EXIT] app=legacy_title_witness kind=0 code=0")
        wait("gui_server: reaped client")
        receipt={"status":"PASS","iso_sha256":digest(args.iso.resolve()),"serial_sha256":digest(serial),
            "content_rect":rect,"chrome_changed_pixels":changes,"content_changed_pixels":0,"manifest_restored_changed_pixels":0,
            "screenshots":{p.name:digest(p) for p in sorted(out.glob("*.png"))},
            "scope":"Ordinary legacy exact HELLO0; initial manifest fallback, two distinct accepted title-only updates, empty restores pixel-exact original; same client pixels/geometry and clean exit."}
        (out/"receipt.json").write_text(json.dumps(receipt,indent=2)+"\n")
        print("PASS native legacy scoped title-only repaint and manifest fallback")
    finally:
        q.quit()
        try:proc.wait(timeout=5)
        except subprocess.TimeoutExpired:proc.terminate();proc.wait()
