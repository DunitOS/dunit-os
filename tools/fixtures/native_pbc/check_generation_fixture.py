#!/usr/bin/env python3
"""Read-only native generation fixture receipt; inspect actual journal bytes."""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import sys
import zlib

TOOLS = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(TOOLS))
from install_disk import capture_gpt, SECTOR_SIZE
from test_installed_disk_root import digest
from test_dunitfs_recovery import headers, assert_slot_crc, regular_image


def journal_bytes(disk, part, header, prefix=""):
    """Read only small journal files from the independently CRC-checked slot."""
    tables = {}
    bitmap, = struct.unpack_from("<I", header.raw, 44)
    node_size, = struct.unpack_from("<I", header.raw, 40)
    max_nodes, = struct.unpack_from("<I", header.raw, 36)
    assert node_size == 256 and max_nodes == 1024
    with disk.open("rb") as stream:
        stream.seek((header.bounds(part)[0] + bitmap) * SECTOR_SIZE)
        records = stream.read(node_size * max_nodes)
        assert len(records) == node_size * max_nodes
        for offset in range(0, len(records), node_size):
            node = records[offset:offset+node_size]
            if not node[0]:
                continue
            n, = struct.unpack_from("<H", node, 128)
            if not 0 < n <= 120:
                raise ValueError("invalid active node path")
            path = node[132:132+n].decode()
            if prefix and not path.startswith(prefix):
                continue
            relative = path.removeprefix(prefix)
            if not relative.startswith("pbc-generations-") or "/" not in relative:
                continue
            if node[1] != 1 or zlib.crc32(node[:252]) != struct.unpack_from("<I", node, 252)[0]:
                raise ValueError("invalid journal node")
            size, = struct.unpack_from("<Q", node, 8)
            start, blocks = struct.unpack_from("<QQ", node, 32)
            if not 0 < size <= 256 or node[4] != 1 or blocks != 1 or start + blocks > part[1]:
                raise ValueError("invalid journal file extent")
            stream.seek((part[0] + start)*SECTOR_SIZE)
            data = stream.read(size)
            if len(data) != size or path in tables:
                raise ValueError("short or duplicate journal file")
            tables[path] = hashlib.sha256(data).hexdigest()
    return tables


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", type=Path)
    parser.add_argument("phase", choices=("stage", "reopen"))
    parser.add_argument("--result", type=Path, required=True)
    args = parser.parse_args()
    root = args.fixture
    report = json.loads(args.result.read_text())
    expected_count = 24 if args.phase == "stage" else 5
    if not (report["ok"] and report["exit_code"] == 0 and report["markers_checked"]
            and not report["missing_markers"] and not report["forbidden_hits"]
            and len(report["commands"]) == expected_count
            and all(not c["timed_out"] and "[PROCESS-RUN] VFS handles clean" in c["serial_output"] for c in report["commands"])):
        raise SystemExit("native fixture failed")
    seed = json.loads((root / "generations-baseline.json").read_text())
    ranges = {int(k): tuple(v) for k,v in seed["ranges"].items()}
    disk = root/"installed.img"
    regular_image(disk); capture_gpt(disk,ranges)
    for i,key in ((1,"esp_sha256"),(2,"system_sha256")):
        if digest(disk,ranges[i]).hex()!=seed[key]:
            raise SystemExit(f"immutable partition {i} changed")
    first, mirror = headers(disk,ranges[3])
    if first != mirror or first.generation <= seed["generation"]:
        raise SystemExit("unexpected V3 generation")
    assert_slot_crc(disk,ranges[3],first)
    data = digest(disk,ranges[3]).hex()
    if data == seed["data_sha256"]:
        raise SystemExit("Data did not change")
    h1,h2,h3 = seed["generation_heads"]
    journal = journal_bytes(disk,ranges[3],first)
    expected = {
        "pbc-generations-main/commit-000001":h1,
        "pbc-generations-main/commit-000002":h2,
        "pbc-generations-main/commit-000003":h3,
        "pbc-generations-pending/commit-000001":h1,
        "pbc-generations-pending/commit-000002":h2,
        "pbc-generations-collision/commit-000001":h1,
        "pbc-generations-retained/commit-000001":h1,
        "pbc-generations-partial/commit-000001":h1,
        "pbc-generations-partial/pending-000002":hashlib.sha256(b"PBC-GENERATION-1\n").hexdigest(),
    }
    for path,pin in expected.items():
        if journal.get(path)!=pin:
            raise SystemExit("journal content mismatch: "+path)
    if any(path.startswith(("pbc-generations-main/pending-", "pbc-generations-pending/pending-")) for path in journal):
        raise SystemExit("published journal still has pending record")
    receipt={"generation":first.generation, "data_sha256":data, "system_sha256":seed["system_sha256"],
             "esp_sha256":seed["esp_sha256"], "generation_heads":seed["generation_heads"],"journal_sha256":journal}
    after=root/"generation-after.json"
    if args.phase=="stage":
        with after.open("x") as stream:
            stream.write(json.dumps(receipt,sort_keys=True,indent=2)+"\n")
    elif receipt!=json.loads(after.read_text()):
        raise SystemExit("read-only reopen changed generation state")
    print("generation",args.phase,"clean, records",len(journal),"DunitFS generation",first.generation)


if __name__=="__main__":
    main()
