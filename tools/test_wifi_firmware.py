#!/usr/bin/env python3
"""Test Wi-Fi profiles, firmware validation, and Gen2 diagnostics on the host."""

import argparse
import hashlib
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
    parser.add_argument("--mt7921-firmware-dir", type=Path,
                        help="validate the exact linux-firmware 20250613 MT7921 pair")
    args = parser.parse_args()
    if args.firmware_dir is not None and not args.firmware_dir.is_dir():
        parser.error("--firmware-dir must name a directory")
    if args.mt7921_firmware_dir is not None and not args.mt7921_firmware_dir.is_dir():
        parser.error("--mt7921-firmware-dir must name a directory")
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
        if args.mt7921_firmware_dir is not None:
            fingerprints = {
                "WIFI_RAM_CODE_MT7961_1.bin": (791652, "09713a36b1645972cd7730beebf3f753c7ee649c9dac181053cc6c42cfd0c6d4"),
                "WIFI_MT7961_patch_mcu_1_2_hdr.bin": (92192, "a9e040e24797310c538f2ddf139f4c0e7ab066d37961ffc1d70be3cc28bb1ce1"),
            }
            for name, (size, sha256) in fingerprints.items():
                path = args.mt7921_firmware_dir / name
                if path.stat().st_size != size or hashlib.sha256(path.read_bytes()).hexdigest() != sha256:
                    raise RuntimeError(f"{name}: expected the exact linux-firmware 20250613 image")
            env = {**os.environ, "DUNIT_TEST_MT7921_FIRMWARE_DIR": str(args.mt7921_firmware_dir.resolve())}
            subprocess.run(
                [str(directory / "test_wifi_firmware_host"), "--ignored", "--exact",
                 "validates_mt7921_firmware_20250613", "--nocapture"],
                check=True, env=env, timeout=30,
            )


if __name__ == "__main__":
    main()
