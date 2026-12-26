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
    name="/app/native_legacy_alloc"
    if name in entries:
        raise ValueError("baseline already contains private fixture")
    entries[name]=args.elf.read_bytes()
    archive=payload/"build"/"initrd.img"
    archive.write_bytes(pack(list(entries.items())))
    shutil.copy2(args.kernel,payload/"build"/"kernel.elf")
    image=out/"seed.img"
    prepare_target(image,192,False,exclusive=True)
    # Standard legacy archive-root boot, not installed-System/Data mode.
    # The sole DunitFS v2 partition is discovered by actual auto_mount.
    build_full_disk(image,payload,ROOT/"limine_minimal.conf","minimal",archive,False,
                    verify_regular_esp=True)
    ranges=partition_ranges(image)
    partition=ranges[2]
    format_dunitfs(image,*partition,entries={"/sentinel.bin":b"ORIGINAL"},version=2)
    import struct
    import zlib
    clean=out/"seed.img"
    corrupt=out/"corrupt.img"
    # Make a fresh sparse synthetic corruption fixture. Never alter the valid
    # seed. Change only one allocation bit and reserialize its existing CRCs.
    subprocess.run(["cp","--sparse=always","--",str(clean),str(corrupt)],check=True)
    with corrupt.open("r+b") as f:
        start=partition[0]*512
        f.seek(start)
        header=bytearray(f.read(512))
        mirror=f.read(512)
        if len(header)!=512 or header[:8]!=b"DUNITFS2" or header!=mirror or struct.unpack_from("<Q",header,24)!=(1,):
            raise ValueError("unexpected v2 fixture headers")
        active,=struct.unpack_from("<I",header,32)
        bitmap_blocks,slot_blocks=struct.unpack_from("<II",header,44)
        slot0,slot1,data_start=struct.unpack_from("<QQQ",header,64)
        if active!=0 or slot0!=2 or slot1!=slot0+slot_blocks or data_start!=slot1+slot_blocks or data_start>=partition[1]:
            raise ValueError("unexpected v2 fixture geometry")
        f.seek(start+slot0*512)
        slot=bytearray(f.read(slot_blocks*512))
        if zlib.crc32(slot)!=struct.unpack_from("<I",header,88)[0]:
            raise ValueError("bad initial v2 slot CRC")
        records=slot[bitmap_blocks*512:]
        record=next((r for i in range(0,len(records),256) if (r:=records[i:i+256])[0] and r[132:132+len(b"sentinel.bin")]==b"sentinel.bin"),None)
        if record is None or record[4]!=1 or struct.unpack_from("<Q",record,8)!=(8,):
            raise ValueError("unexpected v2 sentinel record")
        extent,length=struct.unpack_from("<QQ",record,32)
        if extent!=data_start or length!=1 or not slot[extent//8] & (1<<(extent%8)):
            raise ValueError("unexpected first live sector")
        slot[extent//8] &= ~(1<<(extent%8))
        struct.pack_into("<I",header,88,zlib.crc32(slot))
        struct.pack_into("<I",header,508,zlib.crc32(header[:508]))
        f.seek(start+slot0*512)
        f.write(slot)
        f.seek(start)
        f.write(header)
        f.write(header)
    (out/"layout.json").write_text(json.dumps({
        "partitions":ranges,"sentinel_sector":partition[0]+extent,
        "kernel_sha256":hashlib.sha256(args.kernel.read_bytes()).hexdigest(),
        "elf_sha256":hashlib.sha256(args.elf.read_bytes()).hexdigest(),
        "archive_sha256":hashlib.sha256(archive.read_bytes()).hexdigest(),
    },indent=2)+"\n")
    for mode in ("before","safe","clean"):
        command=f"exec {name} {mode}"
        required=["[TERM-007] Starting main loop",
                  "[DUNITFS] auto-mounted vd0 kind=system at /persist",
                  f"[EXEC] {name} returned code=0","[PROCESS-RUN] VFS handles clean"]
        forbidden=["[PANIC]","[USER-FAULT]","[DUNIT-ROOT] installed", "[DUNIT-ROOT] recovery persist=volatile reason="]
        if mode=="before":
            required.append("[LEGACY-ALLOC-BEFORE] writable admission corrupted existing sentinel")
            forbidden.append("[DUNITFS] degraded read-only mount")
        elif mode=="safe":
            required+=["[LEGACY-ALLOC] unsafe allocation metadata admitted read-only salvage; sentinel unchanged",
                       "[DUNITFS] degraded read-only mount"]
        else:
            required.append("[LEGACY-ALLOC] valid metadata allowed independent write; sentinel unchanged")
            forbidden.append("[DUNITFS] degraded read-only mount")
        marker={"run":{"ready_marker":"[TERM-007] Starting main loop","cmd":[command]},
                "required":required,"forbidden":forbidden}
        (out/(mode+"-markers.json")).write_text(json.dumps(marker,indent=2)+"\n")
    print(f"private v2 sentinel sector={partition[0]+extent}; {image}")

if __name__=="__main__":
    main()
