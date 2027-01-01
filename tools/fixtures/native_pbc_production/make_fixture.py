#!/usr/bin/env python3
"""Actual installed PBC profile; only a new regular disposable disk."""
import argparse,hashlib,json,shutil,subprocess,sys
from pathlib import Path
TOOLS=Path(__file__).resolve().parents[2];ROOT=TOOLS.parent
sys.path.insert(0,str(TOOLS))
from installed_system import load_installed_system
from install_disk import (capture_gpt,copy_boot_files,format_dunitfs,format_esp,
                          validate_installed_ranges,_verify_packaged_esp,run)
from test_installed_disk_root import digest
from test_dunitfs_recovery import headers,assert_slot_crc,regular_image
RANGES={1:(2048,144*2048),2:(145*2048,32*2048),3:(177*2048,15*2048-33)}
A="ff4da9fd03bfb1713ac3bcf3f7c9db983474518985fc14118acf3a7d83c49404"
B="2b307c32c6a9999ee074d66a427b891438c17098a11eef20b5143173606a6238"
H1="1619cb0d816835e4548bdc36bb3fcea80569bedcef1d08f0fd5c804ac41e5d28"
H2="6d3abc23cc7d3647322df018501f5e43c24d91d91797ee8dd33df0e7da804a78"
H3="644c135c6266f29f7000b135cb2fd3ee6543f44aac9adf519529c3f31d5bd756"
WRONG="f"*64
OK="pbc: protected transaction completed; no OS activation"
ERR="pbc: PBC worker refused/failed"
def sha(data):return hashlib.sha256(data).hexdigest()
def markers(path,cases):
    commands=[cmd for cmd,_ in cases]
    actions={cmd:[{"wait_marker":marker,"timeout":45} for marker in evidence] for cmd,evidence in cases}
    required=["[TERM-007] Starting main loop","[INIT] installed-system-v1: managed terminal spawned pid="]
    required+=list(dict.fromkeys(marker for _,evidence in cases for marker in evidence))
    value={"description":"Actual feature-off installed init/DSH/PBC profile",
           "run":{"cmd":commands,"command_actions":actions},
           "required":required,"forbidden":["[PANIC]","[USER-FAULT]","[PBC] PANIC","[DUNIT-ROOT] recovery persist=volatile reason="]}
    path.write_text(json.dumps(value,indent=2)+"\n")
def main():
    parser=argparse.ArgumentParser(description=__doc__)
    for n in ("gpt-writer","kernel","limine-dir","out-dir"):parser.add_argument("--"+n,type=Path,required=True)
    a=parser.parse_args();out=a.out_dir.resolve()
    if a.out_dir.is_symlink() or out.exists() or out.is_relative_to("/dev"):
        raise ValueError("use a new private fixture directory")
    out.mkdir(parents=True)
    profile=load_installed_system(ROOT,32*1024*1024,pbc_v1=True)
    payload=out/"payload"
    for folder in ("build","limine","manifests"):(payload/folder).mkdir(parents=True)
    for name in ("limine","limine-bios.sys","BOOTX64.EFI"):
        shutil.copy2(a.limine_dir/name,payload/"limine"/name)
    shutil.copy2(ROOT/"manifests/installed-modules.txt",payload/"manifests/installed-modules.txt")
    shutil.copy2(a.kernel,payload/"build/kernel.elf")
    archive=payload/"build/initrd.img";archive.write_bytes(profile.rescue_archive)
    disk=out/"installed.img";subprocess.run([str(a.gpt_writer.resolve()),str(disk)],check=True)
    regular_image(disk);validate_installed_ranges(disk,RANGES,3);gpt=capture_gpt(disk,RANGES)
    esp=format_esp(disk,*RANGES[1],verify_regular_esp=True)
    copy_boot_files(payload,esp,ROOT/"limine_minimal.conf","minimal",True,rescue_archive=archive)
    format_dunitfs(disk,*RANGES[2],profile.system_files,version=2,
                   directories=profile.system_directories,executables=profile.executables)
    seeds={}
    for name,data,pin in (("a",b"old inert candidate\n",A),("b",b"new inert candidate\n",B)):
        review=(json.dumps({"format":1,"kind":"offline-stage-review","target":"x86_64","plan_sha256":"1"*64,
            "sdk_sha256":"2"*64,"abi_sha256":"3"*64,"packages":[{"name":"demo","files":[
            {"path":"app/demo.data","size":len(data),"sha256":sha(data),"executable":False}]}]},
            sort_keys=True,separators=(",",":"))+"\n").encode()
        assert sha(review)==pin
        prefix="/var/pbc-inbox/"+name
        seeds[prefix+"/review.json"]=review
        seeds[prefix+"/packages/demo/app/demo.data"]=data
    format_dunitfs(disk,*RANGES[3],seeds,version=3,directories=profile.data_directories)
    assert capture_gpt(disk,RANGES).protected==gpt.protected
    run([str(payload/"limine/limine"),"bios-install",str(disk)])
    assert capture_gpt(disk,RANGES).identity==gpt.identity
    _verify_packaged_esp(disk,*RANGES[1],esp,payload)
    first,mirror=headers(disk,RANGES[3]);assert first==mirror
    assert_slot_crc(disk,RANGES[3],first)
    baseline={"ranges":RANGES,"generation":first.generation,
              "system_sha256":digest(disk,RANGES[2]).hex(),"esp_sha256":digest(disk,RANGES[1]).hex(),
              "data_sha256":digest(disk,RANGES[3]).hex(),"kernel_sha256":sha(a.kernel.read_bytes()),
              "program_sha256":{k:sha(profile.system_files[k]) for k in ("/system/bin/init","/system/bin/dsh","/system/bin/pbc")}}
    (out/"baseline.json").write_text(json.dumps(baseline,indent=2)+"\n")
    stage=[
      ("pbc init",["[PBC-GEN] new empty control",OK]),
      (f"pbc stage a pbc-stage-bad {WRONG}",["manifest pin mismatch",ERR]),
      (f"pbc stage a pbc-stage-a {A}",["protected candidate synced/read back: 1 files, 20 bytes",OK]),
      (f"pbc stage b pbc-stage-b {B}",["protected candidate synced/read back: 1 files, 20 bytes",OK]),
      (f"pbc select pbc-stage-a {A} none",["selected pbc-stage-a head="+H1,OK]),
      (f"pbc select pbc-stage-b {B} {WRONG}",["trusted generation head mismatch",ERR]),
      (f"pbc select pbc-stage-b {B} {H1}",["selected pbc-stage-b head="+H2,OK]),
      (f"pbc rollback pbc-stage-a {A} {H2}",["selected pbc-stage-a head="+H3,OK]),
      (f"pbc current {H3}",["current pbc-stage-a head="+H3,OK]),
      ("touch /var/pbc/denied",["touch: /var/pbc/denied: EACCES"]),
      ("rm /persist/var/pbc/pbc-stage-a/review.json",["rm: /persist/var/pbc/pbc-stage-a/review.json: EACCES"]),
      ("cat /var/pbc/pbc-stage-a/packages/demo/app/demo.data",["old inert candidate"]),
      ("exec /system/bin/fsck_dunit",["[fsck.dunit] verdict=clean"]),
      ("exit",["[INSTALLED-SESSION] stopped pid=","exit=0"]),
    ]
    reopen=[
      (f"pbc current {H3}",["current pbc-stage-a head="+H3,OK]),
      ("cat /var/pbc/pbc-stage-a/packages/demo/app/demo.data",["old inert candidate"]),
      ("exec /system/bin/fsck_dunit",["[fsck.dunit] verdict=clean"]),
      ("exit",["[INSTALLED-SESSION] stopped pid=","exit=0"]),
    ]
    markers(out/"stage-markers.json",stage);markers(out/"reopen-markers.json",reopen)
    print(disk)
if __name__=="__main__":main()
