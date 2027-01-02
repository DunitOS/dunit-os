#!/usr/bin/env python3
"""Offline, diskless native public-CA decoder witness; never a release."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from check_image_profile import read_archive
from check_userspace_elf import check
from pack_initrd import pack

ROOT=Path(__file__).resolve().parents[1]
# Published historical build #827 Minimal, not a purported current build.
STOCK_SHA="bff24ef4a80b8eec2c9e513bf8ae8a0d40e6823afb17deddc1f671bed23586c9"
BLOB_SHA="b8fb038f8445dd7fbe9c0bcd563885530bc559d96db8e6b94568594c16074eb3"
FILES=("github-leaf.der","R36.der","wildcard-29813086713.der","YR1.der","YR.der")
M1="[PBC-CA-AUDIT] exact native DCRT bytes and checksum rejection verified"
M2="[PBC-CA-AUDIT] CT chain, wrong host, bad signature, historical validity and expiry verified; offline only"

def bound(path,cap):
    if path.is_symlink() or not path.is_file() or not 1<=path.stat().st_size<=cap:
        raise ValueError(f"unbounded audit input: {path.name}")
    return path.read_bytes()

def make_test_media(stock,worker,certs,blob,output):
    if stock.is_symlink() or not stock.is_file() or stock.stat().st_size!=76347392:
        raise ValueError("exact stock #827 Minimal required")
    with stock.open("rb") as stream:
        if hashlib.file_digest(stream,"sha256").hexdigest()!=STOCK_SHA:
            raise ValueError("wrong published #827 Minimal identity")
    exe=bound(worker,4*1024*1024);check(exe)
    raw=bound(blob,16*1024)
    if hashlib.sha256(raw).hexdigest()!=BLOB_SHA:
        raise ValueError("review-only root bundle identity differs")
    altered=bytearray(raw);altered[28]^=1
    additions={"/app/native_pbc_public_chain_witness":exe,
               "/assets/pbc-ca-audit/candidate-review.dcrt":raw,
               "/assets/pbc-ca-audit/corrupt-review.dcrt":bytes(altered)}
    additions.update({"/assets/pbc-ca-audit/"+name:bound(certs/name,16*1024) for name in FILES})
    with tempfile.TemporaryDirectory(prefix="dunit-ca-audit-",dir=output.parent) as temp:
        tree=Path(temp)
        for name in ("boot/kernel.elf","boot/root-archive.bin",
                     "boot/limine/limine.conf","boot/limine/limine-uefi-cd.bin","EFI/BOOT/BOOTX64.EFI"):
            dest=tree/name;dest.parent.mkdir(exist_ok=True,parents=True)
            subprocess.run(["xorriso","-osirrox","on","-indev",str(stock),"-extract","/"+name,str(dest)],
                stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,check=True)
        archive=tree/"boot/root-archive.bin";entries=read_archive(archive.read_bytes())
        if additions.keys()&entries.keys() or any("pbc-roots.dcrt" in k or "pbc-fetch.v1" in k for k in entries):
            raise ValueError("unexpected previous PBC network context")
        archive.chmod(0o644);archive.write_bytes(pack(sorted((entries|additions).items())))
        cfg=tree/"boot/limine/limine.conf";text=cfg.read_text()
        for name in ("installer-esp.img","installer-bios.bin"):
            line=f"    module_path: boot():/boot/{name}\n"
            if text.count(line)!=1:raise ValueError("unexpected stock installer config")
            text=text.replace(line,"")
        if "cmdline: mode=terminal\n" not in text:raise ValueError("expected historical direct console")
        cfg.chmod(0o644);cfg.write_text(text.replace("Dunit Minimal","Dunit CA AUDIT TEST ONLY"))
        if any("installer-" in str(p) for p in tree.rglob("*")):raise ValueError("unexpected installer artifact")
        subprocess.run(["xorriso","-as","mkisofs","--efi-boot","boot/limine/limine-uefi-cd.bin",
            "-efi-boot-part","--efi-boot-image","--protective-msdos-label",str(tree),"-o",str(output)],
            check=True,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)

def test(stock,worker,certs,blob,work):
    work.mkdir(parents=True,exist_ok=False)
    media=work/"audit-test-only.iso";make_test_media(stock,worker,certs,blob,media)
    marks=work/"markers.json"
    contract={"required":["[BOOT] firmware=UEFI","[TERM-007] Starting main loop",M1,M2,
                          "[EXEC] /app/native_pbc_public_chain_witness returned code=0",
                          "[PROCESS-RUN] VFS handles clean"],
              "forbidden":["[PANIC]","[USER-FAULT]","[BOOT-GPT] candidate","[PBC-FETCH]"],
              "run":{"cmd":["exec /app/native_pbc_public_chain_witness"]}}
    marks.write_text(json.dumps(contract,indent=2)+"\n")
    args=[sys.executable,str(ROOT/"tools/qemu_test.py"),"--iso",str(media),"--uefi",
          "--accel","tcg","--cpus","2","--mem","512M","--qmp-transport","stdio",
          "--qemu-arg=-nic","--qemu-arg=none",
          "--timeout","240","--boot-timeout","120","--cmd-timeout","60",
          "--post-boot-delay","3","--markers-file",str(marks),"--workdir",str(work),"--json"]
    with (work/"result.json").open("w") as out,(work/"stderr.log").open("w") as err:
        subprocess.run(args,cwd=ROOT,stdout=out,stderr=err,check=True)
    receipt=json.loads((work/"result.json").read_text())
    assert receipt["ok"] and not receipt["missing_markers"] and not receipt["forbidden_hits"]
    serial=(work/"qemu-serial.full.log").read_text(errors="replace")
    i=serial.index(M2);tail=serial[i:]
    match=re.search(r"\[PROCESS-RUN\] exited pid=(\d+) code=0",tail)
    # The historical direct kernel console exec is synchronous. Its own
    # returned status and VFS cleanup replace the DSH WAIT marker.
    assert match and tail.index("[EXEC] /app/native_pbc_public_chain_witness returned code=0")>match.start()
    assert tail.index("[PROCESS-RUN] VFS handles clean")>match.start()
    print("Native exact review-only DCRT parsing, CT chain and corrupt/expired/wrong-host rejection PASS")

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("stock","worker","certs","blob","workdir"):
        p.add_argument("--"+name,type=Path,required=True)
    a=p.parse_args()
    test(*(getattr(a,name).resolve() for name in ("stock","worker","certs","blob","workdir")))
