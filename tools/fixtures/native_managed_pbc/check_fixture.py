#!/usr/bin/env python3
"""Read-only proof of the protected journal and exact same-disk reopen."""
import argparse
import json
from pathlib import Path
import sys
TOOLS = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(TOOLS), str(TOOLS/"fixtures/native_pbc")]
from test_installed_disk_root import digest
from test_dunitfs_recovery import headers, assert_slot_crc, regular_image
from check_generation_fixture import journal_bytes

HEADS = (
    "1619cb0d816835e4548bdc36bb3fcea80569bedcef1d08f0fd5c804ac41e5d28",
    "6d3abc23cc7d3647322df018501f5e43c24d91d91797ee8dd33df0e7da804a78",
    "644c135c6266f29f7000b135cb2fd3ee6543f44aac9adf519529c3f31d5bd756",
)
PREFIX = "var/managed-test/"
EXPECTED = {f"{PREFIX}pbc-generations-main/commit-{i+1:06}": value
            for i, value in enumerate(HEADS)}

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", type=Path)
    parser.add_argument("phase", choices=("stage", "reopen"))
    args = parser.parse_args()
    p = args.fixture
    report = json.loads((p/(args.phase+".json")).read_text())
    assert report["ok"] and not report["missing_markers"] and not report["forbidden_hits"]
    baseline = json.loads((p/"baseline.json").read_text())
    ranges = {int(k):tuple(v) for k,v in baseline["ranges"].items()}
    disk = p/"installed.img"
    regular_image(disk)
    primary, mirror = headers(disk, ranges[3])
    assert primary == mirror
    assert_slot_crc(disk, ranges[3], primary)
    records = journal_bytes(disk, ranges[3], primary, PREFIX)
    assert records == EXPECTED
    result = {key:digest(disk,ranges[index]).hex() for key,index in
              (("esp_sha256",1),("system_sha256",2),("data_sha256",3))}
    assert result["esp_sha256"] == baseline["esp_sha256"]
    assert result["system_sha256"] == baseline["system_sha256"]
    assert result["data_sha256"] != baseline["data_sha256"]
    result.update(generation=primary.generation,records=records)
    if args.phase == "reopen":
        assert result == json.loads((p/"stage-digests.json").read_text())
    (p/(args.phase+"-digests.json")).write_text(json.dumps(result,indent=2)+"\n")
    print("protected journal",args.phase,"clean, records",len(records),"generation",primary.generation)

if __name__ == "__main__":
    main()
