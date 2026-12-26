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
    name="/app/native_payload_barrier"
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
    # Existing contiguous two-sector payload, no Create/OpenTruncate write
    # before the test. Parse its allocated extent, do not guess the LBA.
    format_dunitfs(image,*data,entries={"/payload-barrier.bin":b"A"*1024},version=3)
    from test_dunitfs_recovery import headers
    import struct
    head,_=headers(image,data)
    with image.open("rb") as stream:
        stream.seek(data[0]*512)
        raw=stream.read(512)
        bitmap_blocks,=struct.unpack_from("<I",raw,44)
        slot_start=head.bounds(data)[0]
        stream.seek((slot_start+bitmap_blocks)*512)
        records=stream.read(1024*256)
    record=next((r for i in range(0,len(records),256) if (r:=records[i:i+256])[0] and r[132:132+len(b"payload-barrier.bin")]==b"payload-barrier.bin"),None)
    if record is None or record[4]!=1 or struct.unpack_from("<Q",record,8)!=(1024,):
        raise ValueError("unexpected installed Data fixture record")
    extent,length=struct.unpack_from("<QQ",record,32)
    if length!=2 or extent+length>data[1]:
        raise ValueError("unexpected installed Data fixture extent")
    (out/"layout.json").write_text(json.dumps({
        "partitions":ranges,"payload_sector":data[0]+extent,"fault_sector":data[0]+extent+1,
        "kernel_sha256":hashlib.sha256(args.kernel.read_bytes()).hexdigest(),
        "elf_sha256":hashlib.sha256(args.elf.read_bytes()).hexdigest(),
        "archive_sha256":hashlib.sha256(archive.read_bytes()).hexdigest(),
    },indent=2)+"\n")
    for mode in ("fsync","close","clean","success"):
        command=f"exec {name} {mode}"
        required=["[TERM-007] Starting main loop",
                  "[DUNIT-ROOT] installed system=read-only data=/persist tmp=volatile",
                  f"[EXEC] {name} returned code=0","[PROCESS-RUN] VFS handles clean"]
        if mode=="clean":
            required.append("[NATIVE-PAYLOAD] clean read/close left data unchanged")
        else:
            required+=["[NATIVE-PAYLOAD] final Close returned success and consumed descriptor",
                       "[NATIVE-PAYLOAD] exact file bytes and clean handles"]
            if mode!="close":
                required.append("[NATIVE-PAYLOAD] repeated explicit fsync returned success")
            if mode!="success":
                required.append("[NATIVE-PAYLOAD] cross-sector Write returned EIO and preserved cursor")
        marker={"run":{"ready_marker":"[TERM-007] Starting main loop","cmd":[command]},
                "required":required,
                "forbidden":["[PANIC]","[USER-FAULT]","[DUNIT-ROOT] recovery persist=volatile reason="]}
        (out/(mode+"-markers.json")).write_text(json.dumps(marker,indent=2)+"\n")
    print(f"private DunitFS v3 Data payload sector={data[0]+extent}; fault={data[0]+extent+1}; {image}")

if __name__=="__main__":
    main()
