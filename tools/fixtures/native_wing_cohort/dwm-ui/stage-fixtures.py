#!/usr/bin/env python3
"""Stage two exact static DWM SDK witness developer overlays. No QEMU launch."""
from pathlib import Path
import argparse,hashlib,json,shutil,struct,tomllib
parser=argparse.ArgumentParser(description=__doc__)
for name in ("os-root","stock-assets-overlay","netd-overlay","out","init","dwm-positive","dwm-wrong","ui","wrong-sender","web","network","gui-shbuf"):
    parser.add_argument("--"+name,required=True,type=Path)
args=parser.parse_args()
O=args.os_root.resolve();P=args.out.resolve()
base=args.stock_assets_overlay.resolve();net=args.netd_overlay.resolve()
P.mkdir(parents=True,exist_ok=True)
def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()
def need(v, msg):
    if not v:raise ValueError(msg)
def copy(src,dst):
    need(src.is_file() and not src.is_symlink(),f"missing/linked exact input: {src}")
    dst.parent.mkdir(parents=True,exist_ok=True);shutil.copy2(src,dst)
def static(p):
    b=p.read_bytes()
    need(b[:9]==b"\x7fELF\x02\x01\x01\x00\x00","not native ELF64")
    kind,machine,version,entry,off,_,flags,size,phsize,count=struct.unpack_from("<HHIQQQIHHH",b,16)
    need(kind==2 and machine==62 and entry and phsize==56 and 0<count<=128,"not static ET_EXEC profile")
    for i in range(count):
        t,=struct.unpack_from("<I",b,off+56*i)
        need(t not in (2,3),"dynamic/interpreted role")
CONF='''# Selected developer DWM SDK witness only; no startup app or private fallback.
[meta]
schema_version=1
[layout]
max_windows=1
[desktop]
wallpaper="/assets/wallpapers/wallpaper.bmp"
font="/assets/fonts/DejaVuSans.ttf"
icon_theme="breeze"
logo="/assets/images/logo.rgba"
palette="/assets/dwm/palettes/default.toml"
[application.wing]
name="Wing Native DWM Fixture"
exec="/system/libexec/wing-native-ui"
label="WING"
arguments=[]
[dock]
entries=["wing"]
[launcher]
entries=["wing"]
[startup]
entries=[]
self_test=false
[widgets]
enabled=false
[notifications]
enabled=false
[effects]
anim=false
[shortcuts]
cmd_mod="super"
launcher=true
win_close=true
'''
CATA='''format=1
dwm="/system/libexec/wing-native-dwm"
ui="/system/libexec/wing-native-ui"
web="/system/libexec/wing-native-web"
network="/system/libexec/wing-native-network"
'''
c=tomllib.loads(CONF);need(c["launcher"]["entries"]==["wing"] and c["startup"]["entries"]==[],"not one actual direct input launch")
roles={
    "app/init":(args.init,"88694103e715ee044ef51f803a659408973f4e17c2f36ccab3bc3ec4dd384055"),
    "app/gui_shbuf_peer":(args.gui_shbuf,"f57f381c742f8b958621f1764e96e4a2425256d92990b9756744bce465cc5bf5"),
    "system/libexec/wing-native-ui":(args.ui,"1e08c2b62dbadf2bdc34d4acea644f4353caac784f2463cdfe819cd7455f68b9"),
    "system/libexec/wing-native-web":(args.web,"e2b568055c136295c3688ae31ab9b13225b16a5b628c943a05b30279e23265a0"),
    "system/libexec/wing-native-network":(args.network,"4a9e0f076777210f507c195c602f73e5600424a10322b1f895f9004814e1d9f5"),
    "system/libexec/netd":(net/"system/libexec/netd","76aecdc64e9530d1fcabfa927886b60ace181e834c59da5a471d1d789b74f022"),
}
for mode in ("positive","wrong-sender"):
    out=P/(mode+"-overlay")
    need(not out.exists(),f"refuse mutate previously frozen overlay: {out}")
    dwm=args.dwm_positive if mode=="positive" else args.dwm_wrong
    exact=dict(roles);exact["system/libexec/wing-native-dwm"]=(dwm,"fa570b00f4ad75af2b59b22d4d6b0ef3099a43552e5360036c2ab2a23749f197" if mode=="positive" else "88497f4f49b25b12b336c1c0a98045efe931af9d82f5ce5567d9007657b643c4")
    if mode=="wrong-sender":exact["system/libexec/wing-bootstrap-wrong-sender"]=(args.wrong_sender,"684ff15354f5d32736bc349a1e45cdfc18edfe17c294a9cb71b54ba94188dc41")
    for path,(src,pin) in exact.items():
        static(src);need(pin is None or sha(src)==pin,f"changed native input {path}")
    out.mkdir()
    # Existing genuine stock asset subset (wallpaper, font, icon and logo),
    # and actual current DWM shell profile resources. Nothing synthetic.
    for src,dst in [(base/rel,out/rel) for rel in ("assets/fonts","assets/icons","assets/images","assets/wallpapers")]+[(O/"assets/dwm",out/"assets/dwm")]:
        files=list(src.rglob("*"))
        need(all(not f.is_symlink() for f in files) and sum(f.stat().st_size for f in files if f.is_file())<=32*1024*1024,"asset tree must be bounded and materialized")
        shutil.copytree(src,dst)
    for path in ("assets/dwm/default.toml","system/share/dwm/default.toml"):
        dst=out/path;dst.parent.mkdir(parents=True,exist_ok=True);dst.write_text(CONF)
    copy(base/"system/share/dwm/session.toml",out/"system/share/dwm/session.toml")
    for path in ("system/boot-services/netd.toml","system/share/network/defaults.toml"):
        copy(net/path,out/path)
    cata=out/"system/boot-services/native-wing-dwm-cohort.conf";cata.parent.mkdir(parents=True,exist_ok=True);cata.write_text(CATA)
    for path,(src,pin) in exact.items():copy(src,out/path)
    need(not (out/"system/services/gui-server.toml").exists() and not (out/"system/boot-services/native-wing-cohort.conf").exists(),"conflicting ordinary/old cohort activation")
    # Freeze all actual input bytes for QEMU owner verification.
    lines=[]
    for f in sorted(out.rglob("*")):
        need(not f.is_symlink(),"symlink in fixture root")
        if f.is_file():lines.append(f"{sha(f)}  {f.relative_to(out).as_posix()}")
    mfile=P/(mode+"-overlay.sha256")
    mfile.write_text("\n".join(lines)+"\n")
    expected={"positive":"6d93e544b32fbf31181f67d6eebed3f7db0b23a4f0e52654bb5ea3b80515ffb7",
              "wrong-sender":"07254b6aed830ac82ce702403c3053bb281e3498b9a6ec87ab12317755b19431"}[mode]
    need(sha(mfile)==expected,"actual checked role/assets overlay content mismatch")
    def key(*codes):
        return [{"execute":"send-key","arguments":{"keys":[{"type":"qcode","data":x} for x in codes],"hold-time":80}},{"delay_ms":180}]
    def wait(m,timeout=90):
        return {"wait_marker":m,"timeout":timeout}
    rdy="WING-DWM-COHORT: authenticated DWM READY; awaits one selected launch"
    aux="WING_DWM_UI_FIXTURE actual selected Web/Network replies; awaits real close input"
    passmark="WING_DWM_UI_FIXTURE_PASS actual GUI close and auxiliary retire"
    done="WING-COHORT: reaped actual roles=3; private endpoints closed (UI actual DWM reap report)"
    actions=[wait("gui_server: desktop ready"),wait(rdy)]+key("meta_l","spc")+key("ret")
    actions += [wait("WING_DWM_UI_FIXTURE actual SDK ARGB draw and acknowledged frame"),wait(aux)]
    actions += [{"execute":"screendump","arguments":{"filename":str(P/(mode+"-mapped.ppm"))}}]+key("meta_l","q")
    actions += [wait(passmark),wait("[GUI-EXIT] app=wing kind=0 code=0"),wait(done)]
    # One-shot means no relaunch or ordinary fallback on repeat user click.
    actions += key("meta_l","spc")+key("ret")+[{"delay_ms":600},{"execute":"screendump","arguments":{"filename":str(P/(mode+"-closed.ppm"))}}]
    required=["[GUI] launching /app/init","[INIT] start: PID 1 userspace service manager","[NET] packet queue driver=e1000",
        "[INIT] netd: network grant delivered","[NETD] DHCP bound 10.0.2.15",
        "WING-DWM-COHORT: actual boot supervisor pid=","; native NET_CONTROL handle verified",
        "WING-DWM-COHORT: actual sealed DWM child started pid=",
        "[WING-DWM-LEASE] ordinary startup exact fixed typed endpoints CLOEXEC",
        "gui_server: display master acquired","gui_server: input master acquired","gui_server: cross-process shared buffer OK",
        "gui_server: framebuffer present OK","gui_server: compositor cycle OK","gui_server: desktop ready",rdy,
        "[WING-DWM-LEASE] spawned pid=","WING-DWM-COHORT: authenticated actual DWM-owned UI child pid=",
        "[WING-DWM-LEASE] bootstrap pid=","WING-DWM-COHORT: authenticated DWM Bootstrap sent and registered UI pid=","; SELECT permitted only now",
        "WING_DWM_UI_FIXTURE actual own three typed UI endpoints; report absent; network denied",
        "[WING-SDK] connected expected DWM pid=","[GUI-PRESENT] app=wing",
        "WING_DWM_UI_FIXTURE actual SDK ARGB draw and acknowledged frame",
        "WING-COHORT: two actual auxiliary children started; scope=2 delivered only to NetworkProcess role",
        "WING_COHORT_FIXTURE WEB own two typed endpoints, network denied",
        "WING_COHORT_FIXTURE WEB actual selected peer identity","WING_COHORT_FIXTURE NET actual TCP socket opened and closed",
        "WING_COHORT_FIXTURE NET actual scoped grant accepted, UDP denied, ACK sent","WING_COHORT_FIXTURE NET actual selected peer identity",
        "WING_COHORT_FIXTURE WEB actual network peer framing","WING_COHORT_FIXTURE NET actual web peer framing",aux,
        "WING_DWM_UI_FIXTURE actual DWM close request",passmark,"[GUI-EXIT] app=wing kind=0 code=0",
        "WING-COHORT: reaped role=Web kind=0 code=","WING-COHORT: reaped role=Network kind=0 code=",
        "[WING-DWM-LEASE] reaped pid=","WING-DWM-COHORT: authenticated actual DWM UI reap pid=",done]
    forbidden=["[PANIC]","[USER-FAULT]","[INIT] PANIC in init","[INIT] netd: faulted","[INIT] netd: restart",
        "gui_server: FAIL","WING_DWM_UI_FIXTURE_FAIL","WING_DWM_WRONG_SENDER_FAIL","WING_COHORT_FIXTURE_FAIL","WING_COHORT_FIXTURE FAIL",
        "[WING-DWM-LEASE] failure","[WING-DWM-LEASE] status write failed","[WING-DWM-LEASE] invalid private startup",
        "UI reap unconfirmed","DWM reports no UI child","DWM reports UI launch/Bootstrap failure",
        "malformed, duplicate or wrong-owner report","endpoint close failed; retaining owner","retirement deadline exceeded","partial launch or grant failure",
        "WING-COHORT: sealed UI started; awaits exact selection","WING-DWM-COHORT: phase deadline expired"]
    wrong="WING_DWM_WRONG_SENDER actual forged DWM claim and authenticated wrong self-claim sent"
    reject="[WING-SDK] rejected authenticated wrong Bootstrap sender="
    reap="[WING-DWM-LEASE-TEST] wrong Bootstrap sender reaped pid="
    if mode=="wrong-sender":required += [wrong,reject,reap]
    else:forbidden += [wrong,reject,reap]
    (P/(mode+"-markers.json")).write_text(json.dumps({
        "description":"Developer-only actual DWM-owned SDK UI + selected auxiliary cohort; no WebKit renderer/site claim ("+mode+")",
        "run":{"ready_marker":"gui_server: desktop ready","actions":actions},
        "required":required,"forbidden":forbidden
    },indent=2)+"\n")
    print(mode, "files",len(lines), "role hashes", {k:sha(out/k) for k in exact})
