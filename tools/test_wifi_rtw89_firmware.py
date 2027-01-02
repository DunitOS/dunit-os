#!/usr/bin/env python3
"""Host-only RTL8852BE MFW catalogue tests; no device access."""

import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile

# Unchanged linux-firmware 20250613, rtw89/rtw8852b_fw-1.bin.
# Annotated tag 817b9f9119b0ca0e4699205491a042d8ab4aeaa2
# Peeled commit 12fe085fa4096dedd82a9af0901fb8721379011f
FIRMWARE_SIZE = 1_244_784
FIRMWARE_SHA256 = "81c146406dce47cfdf719f88d0fdb13b75cfb651226650722280ab81f7e331f2"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--firmware-file", type=Path, help="also test the exact pinned official MFW")
    args = parser.parse_args()
    if args.firmware_file is not None:
        source = args.firmware_file
        if not source.is_file() or source.stat().st_size != FIRMWARE_SIZE:
            parser.error("--firmware-file must be the pinned 1244784-byte firmware")
        if hashlib.sha256(source.read_bytes()).hexdigest() != FIRMWARE_SHA256:
            parser.error("--firmware-file SHA-256 does not match linux-firmware 20250613")
        print(f"Verified official MFW: {FIRMWARE_SIZE} bytes, SHA-256 {FIRMWARE_SHA256}", flush=True)

    tools = Path(__file__).resolve().parent
    rustc = os.environ.get("RUSTC", "rustc")
    with tempfile.TemporaryDirectory() as directory:
        binary = Path(directory) / "test_wifi_rtw89_firmware_host"
        subprocess.run(
            [rustc, "--edition=2021", "-Dwarnings", "--test",
             str(tools / "test_wifi_rtw89_firmware_host.rs"), "-o", str(binary)],
            check=True,
        )
        subprocess.run([str(binary)], check=True, timeout=30)
        if args.firmware_file is not None:
            env = {**os.environ, "DUNIT_TEST_RTW89_FIRMWARE_FILE": str(args.firmware_file.resolve())}
            subprocess.run(
                [str(binary), "--ignored", "--exact", "pinned_rtl8852be_mfw_catalogue", "--nocapture"],
                check=True, env=env, timeout=30,
            )


if __name__ == "__main__":
    main()
