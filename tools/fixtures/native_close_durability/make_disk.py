#!/usr/bin/env python3
"""Build a disposable regular installed disk, with prebuilt real native ELF."""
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
from check_image_profile import read_archive
from pack_initrd import pack
from install_disk import build_full_disk, format_dunitfs, partition_ranges, prepare_target

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--elf",type=Path,required=True)
    parser.add_argument("--kernel",type=Path,required=True)
    parser.add_argument("--baseline-archive",type=Path,required=True)
    parser.add_argument("--out-dir",type=Path,required=True)
    args=parser.parse_args()
    subprocess.run([sys.executable,str(TOOLS/"check_userspace_elf.py"),"--arch","x86_64",args.elf],check=True)
    out=args.out_dir.resolve()
    if out.is_relative_to("/dev") or args.out_dir.is_symlink() or out.exists():
        raise ValueError("use a new private regular output directory")
    out.mkdir(parents=True)
    payload=out/"payload"
    for dirname in ("build","limine","manifests"):
        (payload/dirname).mkdir(parents=True)
    for name in ("limine","BOOTX64.EFI","limine-bios.sys"):
        shutil.copy2(ROOT/"limine"/name,payload/"limine"/name)
    shutil.copy2(ROOT/"manifests/installed-modules.txt",payload/"manifests/installed-modules.txt")
    entries=read_archive(args.baseline_archive.read_bytes())
    name="/app/native_close_durability"
    if name in entries:
        raise ValueError("baseline already contains private fixture")
    entries[name]=args.elf.read_bytes()
    archive=payload/"build"/"initrd.img"
    archive.write_bytes(pack(list(entries.items())))
    shutil.copy2(args.kernel,payload/"build"/"kernel.elf")
    image=out/"seed.img"
    prepare_target(image,192,False,exclusive=True)
    build_full_disk(image,payload,ROOT/"limine_minimal.conf","minimal",archive,True,
                    data_fs_version=3,verify_regular_esp=True)
    ranges=partition_ranges(image)
    data=ranges[3]
    # Seed actual regular file data. The test only overwrites an existing
    # sector; the first metadata-header write therefore belongs to close.
    format_dunitfs(image,*data,entries={"/close-probe.bin":b"ORIGINAL",
                                      "/close-secondary.bin":b"SECOND!!"},version=3)
    (out/"layout.json").write_text(json.dumps({
        "partitions":ranges,"fault_sector":data[0],
        "kernel_sha256":hashlib.sha256(args.kernel.read_bytes()).hexdigest(),
        "elf_sha256":hashlib.sha256(args.elf.read_bytes()).hexdigest(),
        "archive_sha256":hashlib.sha256(archive.read_bytes()).hexdigest(),
    },indent=2)+"\n")
    for mode in ("before","fault","control","dup2"):
        command=f"exec {name} {mode}"
        required=["[TERM-007] Starting main loop",
                  "[DUNIT-ROOT] installed system=read-only data=/persist tmp=volatile",
                  f"[EXEC] {name} returned code=0","[PROCESS-RUN] VFS handles clean"]
        if mode=="before":
            required+=["[NATIVE-CLOSE-BEFORE] final close returned false success before explicit fsync"]
        elif mode=="fault":
            required+=["[NATIVE-CLOSE] final actual close returned EIO"]
        elif mode=="control":
            required+=["[NATIVE-CLOSE] control final close succeeded"]
        else:
            required+=["[NATIVE-CLOSE] dup2 replacement preserved despite displaced publication EIO; explicit fsync repaired"]
        if mode in ("before","fault"):
            required+=["[NATIVE-CLOSE] descriptor consumed; failed publication blocked writes; explicit fsync repaired"]
        marker={"run":{"ready_marker":"[TERM-007] Starting main loop","cmd":[command]},
                "required":required,
                "forbidden":["[PANIC]","[USER-FAULT]","[DUNIT-ROOT] recovery persist=volatile reason="]}
        if mode!="before":
            marker["forbidden"].append("[NATIVE-CLOSE-BEFORE]")
        (out/(mode+"-markers.json")).write_text(json.dumps(marker,indent=2)+"\n")
    print(f"private DunitFS v3 Data fault sector={data[0]}; {image}")

if __name__=="__main__":
    main()
