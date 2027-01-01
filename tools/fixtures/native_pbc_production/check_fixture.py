#!/usr/bin/env python3
"""Read-only proof of installed PBC transaction bytes and lack of ambient writes."""
import argparse,hashlib,json,struct,sys,zlib
from pathlib import Path
TOOLS=Path(__file__).resolve().parents[2]
sys.path[:0]=[str(Path(__file__).resolve().parent),str(TOOLS),str(TOOLS/"fixtures/native_pbc")]
from check_generation_fixture import journal_bytes
from test_installed_disk_root import digest
from test_dunitfs_recovery import headers,assert_slot_crc,regular_image
from make_fixture import A,B,H1,H2,H3
PREFIX="var/pbc/"
EXPECTED={f"{PREFIX}pbc-generations-main/commit-{i+1:06}":h for i,h in enumerate((H1,H2,H3))}
def payloads(disk,part,header):
    expected={
      PREFIX+"pbc-stage-a/review.json": A,
      PREFIX+"pbc-stage-b/review.json": B,
      PREFIX+"pbc-stage-a/packages/demo/app/demo.data":hashlib.sha256(b"old inert candidate\n").hexdigest(),
      PREFIX+"pbc-stage-b/packages/demo/app/demo.data":hashlib.sha256(b"new inert candidate\n").hexdigest(),
    }
    found={}
    bitmap,=struct.unpack_from("<I",header.raw,44)
    node_size,=struct.unpack_from("<I",header.raw,40)
    max_nodes,=struct.unpack_from("<I",header.raw,36)
    assert node_size==256 and max_nodes==1024
    with disk.open("rb") as stream:
        stream.seek((header.bounds(part)[0]+bitmap)*512)
        rows=stream.read(node_size*max_nodes);assert len(rows)==node_size*max_nodes
        for offset in range(0,len(rows),node_size):
            node=rows[offset:offset+node_size]
            if not node[0]:continue
            n,=struct.unpack_from("<H",node,128);assert 0<n<=120
            path=node[132:132+n].decode()
            assert path!=PREFIX+"denied" and not path.startswith(PREFIX+"pbc-stage-bad")
            if path not in expected:continue
            assert node[1]==1 and zlib.crc32(node[:252])==struct.unpack_from("<I",node,252)[0]
            size,=struct.unpack_from("<Q",node,8);start,blocks=struct.unpack_from("<QQ",node,32)
            assert node[4]==1 and blocks==1 and 0<size<=512 and start+blocks<=part[1]
            stream.seek((part[0]+start)*512)
            raw=stream.read(size);assert len(raw)==size
            found[path]=hashlib.sha256(raw).hexdigest()
    assert found==expected
    return found
def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture",type=Path);parser.add_argument("phase",choices=("stage","reopen"));a=parser.parse_args();p=a.fixture
    report=json.loads((p/(a.phase+".json")).read_text())
    assert report["ok"] and not report["missing_markers"] and not report["forbidden_hits"]
    b=json.loads((p/"baseline.json").read_text());ranges={int(k):tuple(v) for k,v in b["ranges"].items()};disk=p/"installed.img";regular_image(disk)
    h,m=headers(disk,ranges[3]);assert h==m;assert_slot_crc(disk,ranges[3],h)
    records=journal_bytes(disk,ranges[3],h,PREFIX);assert records==EXPECTED
    verified=payloads(disk,ranges[3],h)
    result={k:digest(disk,ranges[i]).hex() for k,i in (("esp_sha256",1),("system_sha256",2),("data_sha256",3))}
    assert result["esp_sha256"]==b["esp_sha256"] and result["system_sha256"]==b["system_sha256"] and result["data_sha256"]!=b["data_sha256"]
    result.update(generation=h.generation,records=records,payloads=verified)
    if a.phase=="reopen":assert result==json.loads((p/"stage-digests.json").read_text())
    (p/(a.phase+"-digests.json")).write_text(json.dumps(result,indent=2)+"\n")
    print("production PBC",a.phase,"clean, records",len(records),"verified payloads",len(verified),"generation",h.generation)
if __name__=="__main__":main()
