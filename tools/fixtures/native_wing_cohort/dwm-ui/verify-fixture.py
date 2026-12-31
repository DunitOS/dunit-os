#!/usr/bin/env python3
"""Independent real selected DWM SDK witness post-verifier; no guest generator."""
from pathlib import Path
import hashlib,json,re,sys

def require(ok,why):
    if not ok:raise ValueError(why)
def exactly(log,pattern,name):
    matches=list(re.finditer(pattern,log))
    require(len(matches)==1,f"{name}: exactly one actual marker required, got {len(matches)}")
    return matches[0]
def ppm(path):
    raw=Path(path).read_bytes()
    m=re.match(rb"P6\s+(\d+)\s+(\d+)\s+255(?:\r\n|\n| )",raw)
    require(m is not None,"QMP output not P6")
    w,h=map(int,m.groups())
    require((w,h)==(1920,1080) and len(raw)==m.end()+w*h*3,"invalid real QMP display geometry")
    return w,h,raw[m.end():],hashlib.sha256(raw).hexdigest()
def region(image,rgb):
    w,h,p,_=image;rx=bytes.fromhex(rgb);n=0;x0=w;y0=h;x1=-1;y1=-1
    for y in range(0,h,2):
        for x in range(0,w,2):
            i=(y*w+x)*3
            if p[i:i+3]==rx:
                n+=1;x0=min(x0,x);y0=min(y0,y);x1=max(x1,x);y1=max(y1,y)
    return n,(x0,y0,x1,y1)
def verify(mode,serial,mapped,closed):
    log=Path(serial).read_text()
    for bad in ("[PANIC]","[USER-FAULT]","WING_COHORT_FIXTURE_FAIL","WING_DWM_UI_FIXTURE_FAIL","WING_DWM_WRONG_SENDER_FAIL",
                "UI reap unconfirmed","[WING-DWM-LEASE] failure","gui_server: FAIL","retirement deadline exceeded"):
        require(bad not in log,f"forbidden {bad}")
    boot=exactly(log,r"WING-DWM-COHORT: actual boot supervisor pid=(\d+); native NET_CONTROL handle verified","actual boot authority")
    dwm=exactly(log,r"WING-DWM-COHORT: actual sealed DWM child started pid=(\d+)","actual DWM")
    spawn=exactly(log,r"\[WING-DWM-LEASE\] spawned pid=(\d+) conn=(\d+)","one actual DWM UI (including repeated launch attempt)")
    bootstrap=exactly(log,r"\[WING-DWM-LEASE\] bootstrap pid=(\d+) conn=(\d+) bytes=8","actual DWM Bootstrap enqueue")
    reg=exactly(log,r"WING-DWM-COHORT: authenticated DWM Bootstrap sent and registered UI pid=(\d+); SELECT permitted only now","actual registered UI")
    report_spawn=exactly(log,r"WING-DWM-COHORT: authenticated actual DWM-owned UI child pid=(\d+)","PID1 actual UI metadata")
    sdk=exactly(log,r"\[WING-SDK\] connected expected DWM pid=(\d+)","actual SDK peer connection")
    reap=exactly(log,r"\[WING-DWM-LEASE\] reaped pid=(\d+) kind=0 code=0 report=1","actual DWM UI reap/receipt")
    report=exactly(log,r"WING-DWM-COHORT: authenticated actual DWM UI reap pid=(\d+) kind=0 code=0; window and connection closed","PID1 actual UI reap")
    close=exactly(log,r"WING_DWM_UI_FIXTURE actual DWM close request","real close input")
    passed=exactly(log,r"WING_DWM_UI_FIXTURE_PASS actual GUI close and auxiliary retire","actual SDK fixture exit")
    ready=exactly(log,r"WING_DWM_UI_FIXTURE actual SDK ARGB draw and acknowledged frame","SDK draw")
    aux=exactly(log,r"WING_DWM_UI_FIXTURE actual selected Web/Network replies; awaits real close input","actual auxiliary reply")
    done=exactly(log,r"WING-COHORT: reaped actual roles=3; private endpoints closed \(UI actual DWM reap report\)","actual closure")
    ui=int(spawn[1]);dp=int(dwm[1]);bp=int(boot[1]);ci=int(spawn[2])
    require(len({ui,dp,bp})==3 and min(ui,dp,bp)>1 and ci>0,"invalid real role identities")
    require(all(int(m[1])==ui for m in (bootstrap,reg,report_spawn,reap,report)) and int(bootstrap[2])==ci and int(sdk[1])==dp,"exact DWM-owned UI/SDK/report identity mismatch")
    require(sdk.start()<ready.start()<aux.start()<close.start()<passed.start()<reap.start(),"actual SDK lifecycle order")
    require(spawn.start()<bootstrap.start()<reap.start() and report_spawn.start()<reg.start()<report.start()<done.start(),"actual owner lifecycle order")
    for role in ("Web","Network"):
        term=exactly(log,rf"WING-COHORT: reaped role={role} kind=0 code=(-?\d+)","actual "+role+" reap")
        require(int(term[1]) in (0,-9) and term.start()<done.start(),"unexpected auxiliary status")
    result={"actual_boot_pid":bp,"actual_dwm_pid":dp,"actual_ui_pid":ui,"actual_conn":ci,"owner_ui_reap":0,"all_roles_actual_reaped":True}
    if mode=="wrong-sender":
        attack=exactly(log,r"WING_DWM_WRONG_SENDER actual forged DWM claim and authenticated wrong self-claim sent","actual wrong sender")
        attack_reap=exactly(log,r"\[WING-DWM-LEASE-TEST\] wrong Bootstrap sender reaped pid=(\d+) actual_ui=(\d+)","actual wrong sender child reap")
        reject=exactly(log,r"\[WING-SDK\] rejected authenticated wrong Bootstrap sender=(\d+) expected=(\d+)","actual wrong sender rejection")
        sender=int(attack_reap[1])
        require(sender>1 and sender not in {bp,dp,ui} and int(attack_reap[2])==ui and int(reject[1])==sender and int(reject[2])==dp,"wrong sender not actual distinct authenticated child")
        require(attack.start()<attack_reap.start()<bootstrap.start() and reject.start()<sdk.start(),"wrong sender did not precede actual SDK admission")
        result["wrong_sender_actual_pid"]=sender
    else:
        require("wrong Bootstrap sender" not in log and "WING_DWM_WRONG_SENDER" not in log,"test attacker active in ordinary selected fixture")
    a=ppm(mapped);b=ppm(closed);left=region(a,"176c9c");right=region(a,"eb9a24")
    require(left[0]>=5000 and right[0]>=5000,"genuine ARGB two-color SDK surface absent in QMP capture")
    lx,ly,lX,lY=left[1];rx,ry,rX,rY=right[1]
    require(lx<lX<rx<rX and rx-lX<=4 and abs(ly-ry)<=4 and abs(lY-rY)<=4,"actual selected surface two-color geometry inconsistent")
    require(region(b,"176c9c")[0]<500 and region(b,"eb9a24")[0]<500,"selected surface survived confirmed close/relaunch refusal")
    result.update(mapped_ppm_sha256=a[3],closed_ppm_sha256=b[3],actual_color_samples=[left,right],note="SDK fixture only; not WebKit or public screenshot")
    return result
if __name__=="__main__":
    try:
        mode,serial,mapped,closed=sys.argv[1:]
        require(mode in ("positive","wrong-sender"),"unknown mode")
        print(json.dumps(verify(mode,serial,mapped,closed),indent=2))
    except (ValueError,OSError) as exc:
        print(f"FAIL CLOSED: {exc}",file=sys.stderr);raise SystemExit(1)
