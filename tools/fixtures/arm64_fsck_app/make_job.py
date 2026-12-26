#!/usr/bin/env python3
"""Actual fsck_dunit SDK ELF + immutable, installer-formatted DunitFS volume."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import zlib

TOOLS=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(TOOLS))
from install_disk import format_dunitfs, _dunitfs_geometry, _dunitfs_superblock, SECTOR_SIZE
from pack_initrd import pack

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--apps-root",type=Path,required=True)
    parser.add_argument("--out-dir",type=Path,required=True)
    parser.add_argument("--version",type=int,choices=[2,3],default=2)
    parser.add_argument("--variant",choices=["clean","degraded","unrecoverable"],default="clean")
    args=parser.parse_args()
    programs=subprocess.check_output([sys.executable,str(TOOLS/"image_profile.py"),"minimal","--field","programs"],text=True).split()
    if "fsck_dunit" not in programs:
        parser.error("current Minimal lacks fsck_dunit")
    files=[args.apps_root/n for n in programs]
    subprocess.run([sys.executable,str(TOOLS/"check_userspace_elf.py"),"--arch","aarch64",*files],check=True)
    out=args.out_dir
    out.mkdir(parents=True,exist_ok=True)
    input_path="/assets/private-static-input.txt"
    entries=[(f"/app/{p.name}",p.read_bytes()) for p in files]
    # The diagnostic does not read stdin; still give it the same real
    # read-only owner slot, never a fake global descriptor.
    entries.append((input_path,b"diagnostic job\n"))
    (out/"root-archive.bin").write_bytes(pack(entries))
    (out/"selector.txt").write_text(f"DUNIT-PRIVATE-STATIC-APP-1\n/app/fsck_dunit\n{input_path}\n")
    blocks=512 if args.version==2 else 2048
    volume=out/"volume.bin"
    # Never format a host block device; exclusively create a regular file.
    if volume.exists():
        raise SystemExit("output volume already exists; choose a fresh fixture directory")
    with volume.open("xb") as f: f.truncate(blocks*SECTOR_SIZE)
    payload={"/docs/a.txt":b"healthy witness", "/docs/z.txt":b"second witness"}
    format_dunitfs(volume,0,blocks,payload,version=args.version,directories=("/docs",))
    image=bytearray(volume.read_bytes())
    version=args.version
    geom=_dunitfs_geometry(blocks,version)
    nodes_total,nodes_ok,nodes_corrupt,bitmap_errors=3,3,0,0
    generation=1; primary=backup=slot_ok="yes"; code=0
    if args.variant=="degraded":
        # Actual corrupt file record; keep slot CRC and headers valid so the
        # shared scanner diagnoses the real bad node, not a canned result.
        start=geom["slot0_start"]*SECTOR_SIZE
        end=start+geom["slot_blocks"]*SECTOR_SIZE
        # Sorted real records: docs, docs/a.txt, docs/z.txt. Corrupt z.txt.
        record=start+geom["bitmap_blocks"]*SECTOR_SIZE+2*256
        image[record+252]^=1
        sb=_dunitfs_superblock(geom,generation,0,zlib.crc32(image[start:end]))
        image[:SECTOR_SIZE]=sb
        image[SECTOR_SIZE:2*SECTOR_SIZE]=sb
        nodes_ok=2;nodes_corrupt=1;bitmap_errors=1 if version==3 else 0
        code=1
    elif args.variant=="unrecoverable":
        image[0]^=1;image[SECTOR_SIZE]^=1
        nodes_total=nodes_ok=nodes_corrupt=bitmap_errors=generation=0
        primary=backup=slot_ok="no";code=2
    volume.write_bytes(image)
    digest=hashlib.sha256(image).hexdigest()
    verdict=["clean","degraded","unrecoverable"][code]
    result=["filesystem is consistent","filesystem mountable read-only; corrupt nodes will be dropped","filesystem unrecoverable; no valid metadata slot"][code]
    expected=(
        f"[fsck.dunit] verdict={verdict} generation={generation}\n"
        f"[fsck.dunit] superblocks: primary={primary} backup={backup} slot_crc={slot_ok}\n"
        f"[fsck.dunit] nodes: {nodes_ok}/{nodes_total} ok\n"
        f"[fsck.dunit] issues: {nodes_corrupt} corrupt, 0 duplicate path(s), 0 extent error(s), {bitmap_errors} bitmap error(s)\n"
        f"[fsck.dunit] result: {result}\n"
    ).encode()
    (out/"expected-stdout.txt").write_bytes(expected)
    (out/"volume.sha256").write_text(f"{digest}  volume.bin\n")
    marker=json.loads((TOOLS/"arm64_native_call_markers.json").read_text())
    marker["run"]["ready_marker"]="[Green Tea] ARM private VFS static application:"
    marker["required"] += [
        f"[Green Tea] DUNITRD1 archive validated; files={len(entries)}",
        f"bounded ELF files={len(files)} PASS",
        "[Green Tea] ARM EL0 common runnable queue: 5 external fixtures; FIFO, stale generation rejected, retired; no scheduler",
        f"[ARM-APP-CAPTURE] stdout bytes={len(expected)} hex={expected.hex()}",
        "[ARM-APP-CAPTURE] stderr bytes=0 hex=",
        "[ARM-APP-FD] common descriptor table: 3 authentic slot bindings retired; stale identities rejected; no Process",
        f"[Green Tea] ARM private read-only Fsck: volume_bytes={len(image)} verdict={code} generation={generation} nodes={nodes_ok}/{nodes_total} corrupt={nodes_corrupt} bitmap_errors={bitmap_errors}; actual report delivered; no mounted disk or writes",
        "[Green Tea] ARM private VFS static application: image=/app/fsck_dunit",
        f"unsupported=0 Exit({code}); actual root and streams reclaimed; returns="
    ]
    marker["forbidden"] += ["[ARM-APP-FAIL]"]
    (out/"markers.json").write_text(json.dumps(marker,indent=2)+"\n")

if __name__=="__main__":
    main()
