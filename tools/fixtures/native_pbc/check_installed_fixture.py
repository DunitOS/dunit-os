#!/usr/bin/env python3
"""Read-only installed fixture integrity check after native staging and reboot."""
import argparse
import json
from pathlib import Path
import sys
TOOLS = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(TOOLS))
from install_disk import capture_gpt
from test_installed_disk_root import digest
from test_dunitfs_recovery import headers, assert_slot_crc, regular_image

p = argparse.ArgumentParser()
p.add_argument("fixture", type=Path)
p.add_argument("phase", choices=("stage", "reopen"))
p.add_argument("--result", type=Path, required=True)
a = p.parse_args()
report = json.loads(a.result.read_text())
if not (report["ok"] and report["exit_code"] == 0 and report["markers_checked"] and not report["missing_markers"] and not report["forbidden_hits"]):
    raise SystemExit("native harness did not complete successfully")
root = a.fixture
seed = json.loads((root / "baseline.json").read_text())
ranges = {int(k): tuple(v) for k, v in seed["ranges"].items()}
disk = root / "installed.img"
regular_image(disk)
capture_gpt(disk, ranges)
for i, key in [(1, "esp_sha256"), (2, "system_sha256")]:
    if digest(disk, ranges[i]).hex() != seed[key]:
        raise SystemExit(f"immutable partition {i} changed")
first, mirror = headers(disk, ranges[3])
if first != mirror or first.generation <= seed["generation"]:
    raise SystemExit("unexpected v3 publication")
assert_slot_crc(disk, ranges[3], first)
data = digest(disk, ranges[3]).hex()
if data == seed["data_sha256"]:
    raise SystemExit("Data partition did not change during native staging")
receipt = {"generation": first.generation, "data_sha256": data,
           "system_sha256": seed["system_sha256"], "esp_sha256": seed["esp_sha256"],
           "manifest_sha256": seed["manifest_sha256"]}
if a.phase == "stage":
    with (root / "after-stage.json").open("x") as output:
        output.write(json.dumps(receipt, indent=2) + "\n")
else:
    if receipt != json.loads((root / "after-stage.json").read_text()):
        raise SystemExit("read-only re-open modified Data or publication")
print("installed PBC", a.phase, json.dumps(receipt, sort_keys=True))
