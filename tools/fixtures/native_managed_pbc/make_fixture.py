#!/usr/bin/env python3
"""Build a disposable SessionV1 disk with the opt-in scoped PBC transaction fixture."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
TOOLS = Path(__file__).resolve().parents[2]
ROOT = TOOLS.parent
sys.path.insert(0,str(TOOLS))
from install_disk import (capture_gpt, copy_boot_files, format_dunitfs, format_esp,
                          validate_installed_ranges, _verify_packaged_esp, run)
from test_installed_disk_root import digest
from test_dunitfs_recovery import headers, assert_slot_crc, regular_image
from check_userspace_elf import check

RANGES={1:(2048,144*2048),2:(145*2048,32*2048),3:(177*2048,15*2048-33)}
SYSTEM_DIRS=("/dev","/devices","/persist","/run","/tmp","/users","/var","/apps",
             "/system","/system/bin","/system/lib","/system/services","/system/share")

def main():
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("gpt-writer","kernel","init-elf","pbc-elf","fsck-elf","rescue-archive","limine-dir","out-dir"):
        p.add_argument("--"+name,type=Path,required=True)
    a=p.parse_args()
    out=a.out_dir.resolve()
    if a.out_dir.is_symlink() or out.exists() or out.is_relative_to("/dev"):
        raise ValueError("use a new private fixture directory")
    out.mkdir(parents=True)
    payload=out/"payload"
    for folder in ("build","limine","manifests"):
        (payload/folder).mkdir(parents=True)
    for name in ("limine","limine-bios.sys","BOOTX64.EFI"):
        shutil.copy2(a.limine_dir/name,payload/"limine"/name)
    shutil.copy2(ROOT/"manifests/installed-modules.txt",payload/"manifests/installed-modules.txt")
    shutil.copy2(a.kernel,payload/"build/kernel.elf")
    archive=payload/"build/initrd.img"
    shutil.copy2(a.rescue_archive,archive)
    init=a.init_elf.read_bytes(); fsck=a.fsck_elf.read_bytes(); pbc=a.pbc_elf.read_bytes()
    check(init,architecture="x86_64");check(fsck,architecture="x86_64");check(pbc,architecture="x86_64")
    disk=out/"installed.img"
    subprocess.run([str(a.gpt_writer.resolve()),str(disk)],check=True)
    regular_image(disk);validate_installed_ranges(disk,RANGES,3)
    gpt=capture_gpt(disk,RANGES)
    esp=format_esp(disk,*RANGES[1],verify_regular_esp=True)
    copy_boot_files(payload,esp,ROOT/"limine_minimal.conf","minimal",True,rescue_archive=archive)
    files={"/system/bin/init":init,"/system/bin/fsck_dunit":fsck,"/system/bin/pbc":pbc,
           "/system/share/dunit-layout.v1":b"DUNIT-LAYOUT-V1\n",
           "/system/share/dunit-managed-fixture.v1":b"DUNIT-MANAGED-FIXTURE-V1\nvar/managed-test\n"}
    format_dunitfs(disk,*RANGES[2],files,version=2,directories=SYSTEM_DIRS,
                   executables=frozenset(("/system/bin/init","/system/bin/fsck_dunit","/system/bin/pbc")))
    seeds={}
    for name,data,expected in (
        ("a",b"old inert candidate\n","ff4da9fd03bfb1713ac3bcf3f7c9db983474518985fc14118acf3a7d83c49404"),
        ("b",b"new inert candidate\n","2b307c32c6a9999ee074d66a427b891438c17098a11eef20b5143173606a6238")):
        sha=lambda value: hashlib.sha256(value).hexdigest()
        review=(json.dumps({"format":1,"kind":"offline-stage-review","target":"x86_64","plan_sha256":"1"*64,
            "sdk_sha256":"2"*64,"abi_sha256":"3"*64,"packages":[{"name":"demo","files":[
            {"path":"app/demo.data","size":len(data),"sha256":sha(data),"executable":False}]}]},
            sort_keys=True,separators=(",",":"))+"\n").encode()
        assert sha(review)==expected
        prefix="/var/pbc-input-"+name
        seeds[prefix+"/review.json"]=review
        seeds[prefix+"/packages/demo/app/demo.data"]=data
    format_dunitfs(disk,*RANGES[3],seeds,version=3,directories=("/users","/var","/var/managed-test"))
    if capture_gpt(disk,RANGES).protected!=gpt.protected:
        raise ValueError("formatter altered protected GPT")
    run([str(payload/"limine/limine"),"bios-install",str(disk)])
    if capture_gpt(disk,RANGES).identity!=gpt.identity:
        raise ValueError("BIOS installer altered GPT partition identity")
    _verify_packaged_esp(disk,*RANGES[1],esp,payload)
    first,mirror=headers(disk,RANGES[3]);assert first==mirror
    assert_slot_crc(disk,RANGES[3],first)
    baseline={"ranges":RANGES,"generation":first.generation,
              "system_sha256":digest(disk,RANGES[2]).hex(),"esp_sha256":digest(disk,RANGES[1]).hex(),
              "data_sha256":digest(disk,RANGES[3]).hex(),
              "kernel_sha256":hashlib.sha256(a.kernel.read_bytes()).hexdigest(),
              "fixture_elf_sha256":hashlib.sha256(init).hexdigest()}
    (out/"baseline.json").write_text(json.dumps(baseline,indent=2)+"\n")
    for mode,marker in (("stage","[PBC-MANAGED-FIXTURE] initial journal A-B-A PASS"),
                        ("reopen","[PBC-MANAGED-FIXTURE] same disk reopen PASS")):
        required=["[TERM-007] Starting main loop","[INSTALLED-SESSION] init path=/system/bin/init",
                  marker,"[PBC-MANAGED-FIXTURE] ordinary read-only denial PASS","[fsck.dunit] verdict=clean","[PBC-MANAGED-FIXTURE] PASS actual PBC protected transaction","[INSTALLED-SESSION] stopped pid=","exit=0"]
        heads=["1619cb0d816835e4548bdc36bb3fcea80569bedcef1d08f0fd5c804ac41e5d28",
               "6d3abc23cc7d3647322df018501f5e43c24d91d91797ee8dd33df0e7da804a78",
               "644c135c6266f29f7000b135cb2fd3ee6543f44aac9adf519529c3f31d5bd756"]
        required += ["[PBC-GEN] current pbc-stage-a head="+heads[2], "trusted generation head mismatch"]
        if mode=="stage":
            required += ["store grant identity mismatch","expected attenuated writable store directory grant",
                "manifest pin mismatch","protected candidate synced/read back: 1 files, 20 bytes",
                "selected pbc-stage-a head="+heads[0],"selected pbc-stage-b head="+heads[1],"selected pbc-stage-a head="+heads[2]]
        doc={"description":"Actual PBC managed journal transaction worker in installed SessionV1",
             "run":{"actions":[{"wait_marker":"[INSTALLED-SESSION] stopped pid=","timeout":120},{"wait_marker":"exit=0","timeout":15}]},
             "required":required,"forbidden":["[PBC-MANAGED-FIXTURE] FAIL","[PBC-MANAGED-FIXTURE] PANIC","[PANIC]","[USER-FAULT]","[DUNIT-ROOT] recovery persist=volatile reason="]}
        (out/(mode+"-markers.json")).write_text(json.dumps(doc,indent=2)+"\n")
    print(disk)

if __name__=="__main__":
    main()
