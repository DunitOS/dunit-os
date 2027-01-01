#!/usr/bin/env python3
"""Independent offline verifier for regular sparse GPT preservation test images."""
import hashlib, json, struct, sys, zlib
from pathlib import Path
B=512
M=1024*1024
ROOT=Path(__file__).resolve().parent
ESP=bytes.fromhex("28732ac11ff8d211ba4b00a0c93ec93b")
SYSTEM=b"DUNIT\0SYSTEM\0\0\0\x01"
def read(f,lba,n):
    f.seek(lba*B);data=f.read(n*B);assert len(data)==n*B;return data
def digest(f,lba,n):
    f.seek(lba*B);h=hashlib.sha256();left=n*B
    while left:
        data=f.read(min(4*M,left));assert data;h.update(data);left-=len(data)
    return h.hexdigest()
def load_gpt(f,side,blocks):
    header=bytearray(read(f,1 if side=="primary" else blocks-1,1))
    assert header[:8]==b"EFI PART"
    size,crc=struct.unpack_from("<II",header,12);assert size==92
    struct.pack_into("<I",header,16,0);assert zlib.crc32(header[:size])==crc
    current,other,first,last=struct.unpack_from("<QQQQ",header,24)
    assert (current,other,first,last)==((1 if side=="primary" else blocks-1),(blocks-1 if side=="primary" else 1),34,blocks-34)
    start,count,entry,crc=struct.unpack_from("<QIII",header,72)
    assert count==128 and entry==128 and start==(2 if side=="primary" else blocks-33)
    array=read(f,start,32);assert zlib.crc32(array)==crc
    return bytes(header),array
def check(mode,operation,esp_image=None):
    p=ROOT/f"{mode}.img"; baseline=ROOT/f"{mode}-before.json"; meta=json.loads(baseline.read_text())
    blocks=p.stat().st_size//B
    with p.open("rb") as f:
        assert hashlib.sha256(read(f,0,1)).hexdigest()==meta["mbr_sha256"]
        hp,ap=load_gpt(f,"primary",blocks);hb,ab=load_gpt(f,"backup",blocks)
        assert ap==ab and hp[56:72]==hb[56:72]==bytes.fromhex(meta["disk_guid"])
        original={int(i):bytes.fromhex(raw) for i,raw in meta["original_entries"].items()}
        current={i:ap[(i-1)*128:i*128] for i in range(1,129)}
        for i in (1,4,12):
            assert current[i]==original[i],f"neighbor GPT raw slot {i} changed"
            witness=meta["neighbors"][str(i)]
            assert digest(f,witness["first_mib"]*M//B,(witness["end_mib"]-witness["first_mib"])*M//B)==witness["sha256"]
        start,end=meta["target_first_lba"],meta["target_last_lba"]+1
        outside=[(34,start-34),(end,blocks-33-end)]
        outside_hashes=[digest(f,lba,n) for lba,n in outside]
        if operation=="before":
            assert all(current[i]==original.get(i,bytes(128)) for i in current)
            meta["outside_hashes"]=outside_hashes;baseline.write_text(json.dumps(meta,indent=2)+"\n")
        else:
            assert outside_hashes==meta["outside_hashes"],"non-target disk bytes changed"
            eslot=2;sslot=7 if mode=="selected" else 3
            for i in current:
                if i not in (eslot,sslot): assert current[i]==original.get(i,bytes(128)),f"unexpected slot {i} changed"
            esp=current[eslot];system=current[sslot]
            assert esp[:16]==ESP and system[:16]==SYSTEM
            def span(e):return struct.unpack_from("<QQ",e,32)
            esp_start,esp_end=span(esp);root_start,root_end=span(system)
            assert esp_start==start and esp_end+1==root_start and root_end+1==end
            assert len({esp[16:32],system[16:32],*map(lambda e:e[16:32],original.values())})==len(original)+2
            assert digest(f,esp_start,esp_end-esp_start+1)==hashlib.file_digest(Path(esp_image).open("rb"),"sha256").hexdigest()
    print(mode,operation,": both GPT copies, original PMBR, exact raw slots, three FAT witnesses and all bytes outside authorized range verified")
if __name__=="__main__":check(sys.argv[1],sys.argv[2],sys.argv[3] if len(sys.argv)>3 else None)
