#!/usr/bin/env python3
"""Verify Qualcomm host inventory/format contracts with optional pinned files."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--firmware-dir", type=Path, help="exact linux-firmware 20250613 paths under ath10k/ath11k/ath12k")
    options = parser.parse_args()
    root = Path(__file__).resolve().parent
    if options.firmware_dir is not None:
        pins = json.loads((root / "wifi_qualcomm_firmware_pins.json").read_text())
        for relative, expected in pins["files"].items():
            path = options.firmware_dir / relative
            if path.stat().st_size != expected["bytes"] or hashlib.sha256(path.read_bytes()).hexdigest() != expected["sha256"]:
                raise RuntimeError(f"{relative}: expected exact {pins['linux_firmware_commit']} bytes")
        print(f"Verified {len(pins['files'])} official pinned files",flush=True)
    with tempfile.TemporaryDirectory() as temporary:
        binary = Path(temporary) / "qualcomm-host"
        subprocess.run([os.environ.get("RUSTC", "rustc"), "--edition=2021", "-Dwarnings", "--test", str(root / "test_wifi_qualcomm_firmware_host.rs"), "-o", str(binary)], check=True)
        subprocess.run([str(binary)], check=True, timeout=30)
        if options.firmware_dir is not None:
            env = {**os.environ, "DUNIT_TEST_QUALCOMM_FIRMWARE_DIR": str(options.firmware_dir.resolve())}
            result = subprocess.run([str(binary), "--ignored", "--exact", "official_candidate_catalogues_and_envelopes", "--nocapture"], timeout=30, env=env, text=True, capture_output=True)
            print(result.stdout, end="")
            if result.stderr:
                print(result.stderr, end="")
            result.check_returncode()
            observed = {line.split(" bytes=", 1)[0] for line in result.stdout.splitlines()
                        if line.startswith(("ath10k/", "ath11k/", "ath12k/"))}
            if observed != set(pins["files"]):
                raise RuntimeError("actual runtime candidate paths differ from the pin manifest")


if __name__ == "__main__":
    main()
