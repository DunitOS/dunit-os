#!/usr/bin/env python3
"""Build a non-installing, offline, volatile native PBC binary test Live ISO."""
from __future__ import annotations
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from check_image_profile import read_archive, verify_entries
from pack_initrd import pack
from pack_protected_installer import read_regular
from installed_system import _read_managed_pbc

ROOT=Path(__file__).resolve().parents[1]
PIN="efbed50f87a571fcf3f87874c0819d7c0c328f51d861765ddebb02879b699aac"
EXPECTED={"app/bzip2","system/include/bzlib.h","system/lib/libbz2.a","system/share/licenses/bzip2/LICENSE"}
PREFIX="/assets/pbc-live/"

def reviewed(stage:Path,manifest:Path):
    raw=read_regular(manifest,128*1024)
    if hashlib.sha256(raw).hexdigest()!=PIN:raise RuntimeError("expected exact reviewed native bzip2 manifest")
    review=json.loads(raw)
    package,=review["packages"]
    if package["name"]!="bzip2" or {f["path"] for f in package["files"]}!=EXPECTED:
        raise RuntimeError("unexpected review inventory")
    expected={"bzip2/"+p for p in EXPECTED}
    actual={p.relative_to(stage).as_posix() for p in stage.rglob("*") if p.is_file()}
    if actual!=expected or any(p.is_symlink() for p in stage.rglob("*")):
        raise RuntimeError("stage inventory mismatch")
    entries={PREFIX+"profile.v1":b"DUNIT-PBC-LIVE-V1\n",PREFIX+"review.json":raw}
    for f in package["files"]:
        path="bzip2/"+f["path"];data=read_regular(stage/path,f["size"],exact=True)
        if hashlib.sha256(data).hexdigest()!=f["sha256"]:raise RuntimeError("reviewed artifact digest mismatch")
        entries[PREFIX+"reviewed-stage/"+path]=data
    return entries

def build(stock:Path,stage:Path,review:Path,out:Path):
    if out.exists() or out.is_symlink() or out.resolve().is_relative_to("/dev"):
        raise RuntimeError("fresh regular ISO output required")
    data=read_regular(stock,32*1024*1024);entries=read_archive(data);verify_entries(entries,"minimal")
    del entries["/app/pbc"]  # Replace the verified stock discovery client only in this test image.
    extras=reviewed(stage,review)
    extras["/app/pbc"]=_read_managed_pbc(ROOT,8*1024*1024)
    make_iso(entries,extras,out)

def make_iso(entries,extras,out,kernel=None):
    if out.exists() or out.is_symlink() or out.resolve().is_relative_to("/dev"):
        raise RuntimeError("fresh regular ISO output required")
    if entries.keys()&extras.keys():raise RuntimeError("Live payload overlap")
    out.parent.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".pbc-live-",dir=out.parent) as tmp:
        work=Path(tmp);tree=work/"tree"
        (tree/"boot/limine").mkdir(parents=True);(tree/"EFI/BOOT").mkdir(parents=True)
        (tree/"boot/root-archive.bin").write_bytes(pack(sorted((entries|extras).items())))
        for src,dst in ((kernel or ROOT/"build/kernel.elf","boot/kernel.elf"),(ROOT/"limine/BOOTX64.EFI","EFI/BOOT/BOOTX64.EFI")):
            shutil.copyfile(src,tree/dst)
        for name in ("limine-bios.sys","limine-bios-cd.bin","limine-uefi-cd.bin"):
            shutil.copyfile(ROOT/"limine"/name,tree/"boot/limine"/name)
        cfg=(ROOT/"limine_minimal.conf").read_text()
        for module in ("installer-esp.img","installer-bios.bin"):
            line="    module_path: boot():/boot/"+module+"\n"
            if cfg.count(line)!=1:raise RuntimeError("unexpected stock config")
            cfg=cfg.replace(line,"")
        if cfg.count("cmdline: mode=terminal\n")!=1:raise RuntimeError("unexpected stock terminal mode")
        cfg=cfg.replace("cmdline: mode=terminal\n","cmdline: mode=terminal dunit.root=recovery\n")
        cfg=cfg.replace("interface_branding: Dunit Minimal","interface_branding: Dunit Live PBC Test")
        (tree/"boot/limine/limine.conf").write_text(cfg)
        staged=work/"pbc-live-test.iso"
        subprocess.run(["xorriso","-as","mkisofs","-b","boot/limine/limine-bios-cd.bin","-no-emul-boot","-boot-load-size","4","-boot-info-table","--efi-boot","boot/limine/limine-uefi-cd.bin","-efi-boot-part","--efi-boot-image","--protective-msdos-label",str(tree),"-o",str(staged)],check=True)
        subprocess.run([str(ROOT/"limine/limine"),"bios-install",str(staged)],check=True)
        os.link(staged,out,follow_symlinks=False)
    print(out)

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--stock",type=Path,required=True)
    p.add_argument("--stage",type=Path,required=True)
    p.add_argument("--review",type=Path,required=True)
    p.add_argument("--out",type=Path,required=True)
    a=p.parse_args();build(a.stock,a.stage,a.review,a.out)
