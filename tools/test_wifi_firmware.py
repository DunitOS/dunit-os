#!/usr/bin/env python3
"""Test Wi-Fi profiles, firmware validation, and Gen2 diagnostics on the host."""

import argparse
import os
from pathlib import Path
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--firmware-dir",
        type=Path,
        help="also validate Intel ucode files in this directory (.ucode or .ucode.zst)",
    )
    args = parser.parse_args()
    if args.firmware_dir is not None and not args.firmware_dir.is_dir():
        parser.error("--firmware-dir must name a directory")
    tools = Path(__file__).resolve().parent
    rustc = os.environ.get("RUSTC", "rustc")
    fixtures = (
        "test_wifi_firmware_host",
        "test_wifi_gen2_context_host",
        "test_wifi_gen2_alive_host",
        "test_wifi_gen2_nvm_host",
        "test_wifi_gen2_pci_host",
    )
    with tempfile.TemporaryDirectory() as directory:
        directory = Path(directory)
        for fixture in fixtures:
            binary = directory / fixture
            subprocess.run(
                [rustc, "--edition=2021", "--test", str(tools / f"{fixture}.rs"), "-o", str(binary)],
                check=True,
            )
            subprocess.run([str(binary)], check=True, timeout=30)
        if args.firmware_dir is not None:
            env = {**os.environ, "DUNIT_TEST_WIFI_FIRMWARE_DIR": str(args.firmware_dir.resolve())}
            subprocess.run(
                [str(directory / "test_wifi_firmware_host"), "--ignored", "--exact",
                 "validates_installed_ucode", "--nocapture"],
                check=True,
                env=env,
                timeout=30,
            )


if __name__ == "__main__":
    main()
