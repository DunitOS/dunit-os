#!/usr/bin/env python3
"""Actual DWM SDK Live welcome/installer QEMU acceptance on regular images."""
import argparse,hashlib,json,subprocess,sys,tempfile
from pathlib import Path
from fixtures.preserve_install import make_fixture,check_fixture
ROOT=Path(__file__).resolve().parents[1]
WELCOME="[WELCOME] native SDK window presented; direct installer denied"
DISKS="[WELCOME] disks loaded count=1"
PLAN="[WELCOME] exact plan preview received token="
SUCCESS="[WELCOME] installation success rendered"
FATAL=["[PANIC]","[USER-FAULT]","application failed:","[GUI-EXIT] app=gui_welcome","[WELCOME] installation outcome uncertain"]
LIVE=[WELCOME,"[WELCOME] Live DWM client started","[WELCOME-INSTALLER] private worker ready","gui_server: desktop ready"]
def digest(path):
    with path.open("rb") as f:return hashlib.file_digest(f,"sha256").hexdigest()
def move(a,x,y,repeat=1):
    a.append({"relative_motion":{"x":x,"y":y,"repeat":repeat,"interval":0.08}})
def click(a):
    a.extend([{"delay_ms":180},{"execute":"input-send-event","arguments":{"events":[{"type":"btn","data":{"button":"left","down":True}}]}},{"delay_ms":80},{"execute":"input-send-event","arguments":{"events":[{"type":"btn","data":{"button":"left","down":False}}]}},{"delay_ms":250}])
def wait(a,marker,timeout=60,occurrences=1):
    a.append({"wait_marker":marker,"timeout":timeout,"occurrences":occurrences})
def preview_actions(whole,selected=False):
    a=[];move(a,120,77,8);click(a);wait(a,DISKS);a.append({"delay_ms":500})
    move(a,0,-94,2);click(a)
    if whole:
        move(a,-60,58);click(a);move(a,-20,0);move(a,0,99,3)
    elif selected:
        # Selected GPT slot 7, with the original neighboring EFI/Data entries.
        move(a,-90,0,2);move(a,0,58);click(a)
        move(a,90,0,2);move(a,0,44);click(a)
        a += [{"type_text":"7","submit":False,"key_interval_ms":90},{"delay_ms":300}]
        move(a,-80,0);move(a,0,127,2)
    else:
        move(a,-80,0);move(a,0,119,3)
    click(a);wait(a,PLAN);a.append({"delay_ms":1600});return a
def confirm_actions(a,whole,commit_marker):
    # The disabled control must not install before typed approval.
    move(a,-75,0,2);click(a);a.append({"delay_ms":600})
    move(a,115,0,2);move(a,0,-85);click(a)
    a += [{"type_text":"ERASE" if whole else "INSTALL","submit":False,"key_interval_ms":90},{"delay_ms":500}]
    move(a,-115,0,2);move(a,0,85);click(a)
    wait(a,commit_marker,120);wait(a,SUCCESS,120);a.append({"delay_ms":1800})
def run(work,iso,device,name,actions,required,forbidden,accel,installed=False):
    assert device.is_file() and not device.is_symlink() and device.is_relative_to(work)
    marker={"run":{"actions":actions} if actions else {},"required":required,"forbidden":forbidden}
    mf=work/(name+".markers.json");mf.write_text(json.dumps(marker,indent=2))
    args=[sys.executable,str(ROOT/"tools/qemu_test.py"),"--uefi","--accel",accel,"--cpus","2","--mem","1024M","--qmp-transport","stdio",
          "--ready-marker","gui_server: desktop ready","--markers-file",str(mf),"--workdir",str(work/(name+"-run")),
          "--boot-timeout","240","--timeout","720","--cmd-timeout","400","--linger","3","--screenshot",str(work/(name+".ppm")),"--json"]
    if installed:args += ["--disk",str(device),"--disk-bus","nvme"]
    else:args += ["--iso",str(iso),"--qemu-arg=-drive","--qemu-arg="+f"if=none,id=nvm,file={device},format=raw",
        "--qemu-arg=-device","--qemu-arg=nvme,id=nvme0,serial=DUNITWELCOME","--qemu-arg=-device","--qemu-arg=nvme-ns,bus=nvme0,drive=nvm,nsid=1,logical_block_size=512,physical_block_size=4096"]
    with (work/(name+".json")).open("w") as out,(work/(name+".stderr")).open("w") as err:
        subprocess.run(args,cwd=ROOT,stdout=out,stderr=err,check=True)
    assert json.loads((work/(name+".json")).read_text())["ok"]
def reopen(work,iso,disk,name,slot,accel):
    run(work,iso,disk,name,[],["[BOOT] firmware=UEFI",f"[BOOT-GPT] candidate device=nvme0n1 partition={slot}",
        "[DUNITFS] auto-mounted nvme0n1 kind=system at /persist","gui_server: desktop ready","gui_server: no startup apps to autostart"],
        ["[WELCOME]","[WELCOME-INSTALLER]",*FATAL],accel,True)
def test(work,iso,accel,free,selected):
    disk=work/"blank.img"
    with disk.open("xb") as f:f.truncate(384*1024*1024)
    baseline=digest(disk)
    a=preview_actions(True);move(a,-115,0,2);click(a);wait(a,"[WELCOME] installer plan cancelled");wait(a,DISKS,60,2)
    run(work,iso,disk,"cancel",a,[*LIVE,DISKS,PLAN,"[WELCOME] installer plan cancelled"],
        [*FATAL,"[INSTALL] transaction committed","[INSTALL-PRESERVE] both GPT copies committed",SUCCESS],accel)
    assert digest(disk)==baseline,"preview/cancel wrote to blank disk"
    a=preview_actions(True);confirm_actions(a,True,"[INSTALL] transaction committed")
    run(work,iso,disk,"whole",a,[*LIVE,DISKS,PLAN,"[INSTALL] ESP payload read-back verified","[INSTALL] transaction committed",SUCCESS],FATAL,accel)
    esp=work/"installer-esp.img"
    subprocess.run(["xorriso","-osirrox","on","-indev",str(iso),"-extract","/boot/installer-esp.img",str(esp)],check=True)
    with disk.open("rb") as f:
        f.seek(2048*512);h=hashlib.sha256();left=esp.stat().st_size
        while left:
            buf=f.read(min(4*1024*1024,left));assert buf;h.update(buf);left-=len(buf)
    assert h.hexdigest()==digest(esp),"GUI-installed ESP does not match Live payload"
    reopen(work,iso,disk,"whole-reopen",2,accel)
    if free or selected:
        make_fixture.ROOT=work;check_fixture.ROOT=work
        templates={i:make_fixture.template(i) for i in make_fixture.SLOTS}
        for mode,slot,enabled in [("free",3,free),("selected",7,selected)]:
            if not enabled:continue
            make_fixture.create(mode,templates);check_fixture.check(mode,"before")
            disk=work/(mode+".img");a=preview_actions(False,mode=="selected");confirm_actions(a,False,"[INSTALL-PRESERVE] both GPT copies committed")
            run(work,iso,disk,mode,a,[*LIVE,DISKS,PLAN,"[INSTALL-PRESERVE] full ESP and filesystem verified","[INSTALL-PRESERVE] both GPT copies committed",SUCCESS],FATAL,accel)
            check_fixture.check(mode,"after",esp);reopen(work,iso,disk,mode+"-reopen",slot,accel);check_fixture.check(mode,"after",esp)
    print("[LIVE-WELCOME] actual SDK preview/cancel/typed whole-disk commit and installed no-autostart verified")
def main():
    p=argparse.ArgumentParser(description=__doc__);p.add_argument("--iso",type=Path,required=True);p.add_argument("--workdir",type=Path,default=ROOT/"build/live-welcome");p.add_argument("--accel",choices=("tcg","kvm"),default="tcg");p.add_argument("--free",action="store_true");p.add_argument("--selected",action="store_true")
    a=p.parse_args();iso=a.iso.resolve(strict=True)
    if not iso.is_file():raise RuntimeError("ISO must be a regular file")
    parent=a.workdir.resolve();parent.mkdir(parents=True,exist_ok=True)
    work=Path(tempfile.mkdtemp(prefix="welcome-",dir=parent));print("disposable images and logs:",work,flush=True)
    test(work,iso,a.accel,a.free,a.selected)
if __name__=="__main__":main()
