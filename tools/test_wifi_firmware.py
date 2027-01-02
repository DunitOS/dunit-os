#!/usr/bin/env python3
"""Test Wi-Fi profiles, firmware validation, and Gen2 diagnostics on the host."""

import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile


def verify_pinned(directory, fingerprints, label):
    for name, (size, sha256) in fingerprints.items():
        path = directory / name
        if path.stat().st_size != size or hashlib.sha256(path.read_bytes()).hexdigest() != sha256:
            raise RuntimeError(f"{name}: expected the exact {label} image")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--firmware-dir",
        type=Path,
        help="also validate Intel ucode files in this directory (.ucode or .ucode.zst)",
    )
    parser.add_argument("--mt7921-firmware-dir", type=Path,
                        help="validate the exact linux-firmware 20250613 MT7921 pair")
    parser.add_argument("--mt7922-firmware-dir",type=Path,
                        help="validate the exact linux-firmware 20250613 MT7922 pair")
    parser.add_argument("--gen2-phy-firmware-dir", type=Path,
                        help="validate the four exact Intel API 77 PHY/RLC, TX and MLD layout witnesses")
    parser.add_argument("--rtw89-firmware-dir", type=Path,
                        help="validate the exact linux-firmware 20250613 RTL8852BE MFW")
    args = parser.parse_args()
    if args.firmware_dir is not None and not args.firmware_dir.is_dir():
        parser.error("--firmware-dir must name a directory")
    if args.mt7921_firmware_dir is not None and not args.mt7921_firmware_dir.is_dir():
        parser.error("--mt7921-firmware-dir must name a directory")
    if args.mt7922_firmware_dir is not None and not args.mt7922_firmware_dir.is_dir():
        parser.error("--mt7922-firmware-dir must name a directory")
    if args.gen2_phy_firmware_dir is not None and not args.gen2_phy_firmware_dir.is_dir():
        parser.error("--gen2-phy-firmware-dir must name a directory")
    if args.rtw89_firmware_dir is not None and not args.rtw89_firmware_dir.is_dir():
        parser.error("--rtw89-firmware-dir must name a directory")
    tools = Path(__file__).resolve().parent
    rustc = os.environ.get("RUSTC", "rustc")
    fixtures = (
        "test_wifi_firmware_host",
        "test_wifi_gen2_context_host",
        "test_wifi_gen2_alive_host",
        "test_wifi_gen2_nvm_host",
        "test_wifi_gen2_pci_host",
        "test_wifi_rtw89_firmware_host",
        "test_wifi_rtw89_fwdl_host",
        "test_wifi_rtw89_fwcmd_host",
        "test_wifi_rtw89_rx_host",
        "test_wifi_qualcomm_firmware_host",
        "test_wifi_gen2_phy_host",
        "test_wifi_gen2_tx_complete_host",
        "test_wifi_gen2_mld_mac_host",
        "test_wifi_gen2_mld_link_sta_host",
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
            verify_pinned(args.mt7921_firmware_dir, fingerprints, "linux-firmware 20250613")
            env = {**os.environ, "DUNIT_TEST_MT7921_FIRMWARE_DIR": str(args.mt7921_firmware_dir.resolve())}
            subprocess.run(
                [str(directory / "test_wifi_firmware_host"), "--ignored", "--exact",
                 "validates_mt7921_firmware_20250613", "--nocapture"],
                check=True, env=env, timeout=30,
            )

        if args.mt7922_firmware_dir is not None:
            fingerprints={
                "WIFI_RAM_CODE_MT7922_1.bin":(1018820,"a34ac1c76b7108b86735adf0056d994ee25a6162368a7df968a03e8b6f9d4ea6"),
                "WIFI_MT7922_patch_mcu_1_1_hdr.bin":(137632,"be18da572147c075a1951eb24d82f9c2d44de7cf3762b4b543fdba5565cb91e0"),
            }
            verify_pinned(args.mt7922_firmware_dir,fingerprints,"linux-firmware 20250613 MT7922")
            env={**os.environ,"DUNIT_TEST_MT7922_FIRMWARE_DIR":str(args.mt7922_firmware_dir.resolve())}
            subprocess.run([str(directory/"test_wifi_firmware_host"),"--ignored","--exact","validates_mt7922_firmware_20250613","--nocapture"],check=True,env=env,timeout=30)

        if args.rtw89_firmware_dir is not None:
            fingerprints = {
                "rtw8852b_fw-1.bin": (1244784, "81c146406dce47cfdf719f88d0fdb13b75cfb651226650722280ab81f7e331f2"),
            }
            verify_pinned(args.rtw89_firmware_dir, fingerprints, "linux-firmware 20250613")
            env = {**os.environ, "DUNIT_TEST_RTW89_FIRMWARE_FILE": str(
                (args.rtw89_firmware_dir / "rtw8852b_fw-1.bin").resolve())}
            for fixture, test in (
                ("test_wifi_rtw89_firmware_host", "pinned_rtl8852be_mfw_catalogue"),
                ("test_wifi_rtw89_fwdl_host", "pinned_ce_images_have_exact_geometry_and_ordered_packet_bytes"),
                ("test_wifi_rtw89_fwcmd_host", "exact_ce_images_build_all_ax_fwcmd_descriptors_without_reclaiming_last8"),
            ):
                subprocess.run(
                    [str(directory / fixture), "--ignored", "--exact", test, "--nocapture"],
                    check=True, env=env, timeout=30,
                )

        if args.gen2_phy_firmware_dir is not None:
            fingerprints = {
                "iwlwifi-cc-a0-77.ucode": (1367700, "10a1fe60f759a2c8349ba1da4ea82c7224539d5b192a4495b8086d232ab777a2"),
                "iwlwifi-Qu-b0-hr-b0-77.ucode": (1406184, "fd8955013da5c5d1c283dfa80c3c6ac86d5281f7ea5c08c389c3c58210c80217"),
                "iwlwifi-Qu-c0-hr-b0-77.ucode": (1406200, "4c58c4b5f06edb55889342b85697e48c7b206e97a67b9cd0374b98f26eaf5f13"),
                "iwlwifi-QuZ-a0-hr-b0-77.ucode": (1406320, "64daf4e67f107249d1353014d41f116cc8a48122db1a3d82b79fde292211dbdc"),
            }
            verify_pinned(args.gen2_phy_firmware_dir, fingerprints, "linux-firmware 397a1b97")
            env = {**os.environ, "DUNIT_TEST_PHY_FIRMWARE_DIR": str(args.gen2_phy_firmware_dir.resolve())}
            subprocess.run(
                [str(directory / "test_wifi_gen2_phy_host"), "--ignored", "--exact",
                 "pinned_firmware_images_match_and_serialize", "--nocapture"],
                check=True, env=env, timeout=30,
            )
            env = {**os.environ, "DUNIT_TEST_TX_FIRMWARE_DIR": str(args.gen2_phy_firmware_dir.resolve())}
            subprocess.run(
                [str(directory / "test_wifi_gen2_tx_complete_host"), "--ignored", "--exact",
                 "exact_firmware_metadata_selects_tx_layout_but_not_station_abi", "--nocapture"],
                check=True, env=env, timeout=30,
            )
            env = {**os.environ, "DUNIT_TEST_MLD_FIRMWARE_DIR": str(args.gen2_phy_firmware_dir.resolve())}
            subprocess.run(
                [str(directory / "test_wifi_gen2_mld_mac_host"), "--ignored", "--nocapture"],
                check=True, env=env, timeout=30,
            )
            env = {**os.environ, "DUNIT_TEST_MLD_LINK_STA_FIRMWARE_DIR": str(args.gen2_phy_firmware_dir.resolve())}
            subprocess.run(
                [str(directory / "test_wifi_gen2_mld_link_sta_host"), "--ignored", "--nocapture"],
                check=True, env=env, timeout=30,
            )
            env = {**os.environ, "DUNIT_TEST_MLD_LIFECYCLE_FIRMWARE_DIR": str(args.gen2_phy_firmware_dir.resolve())}
            subprocess.run(
                [str(directory / "test_wifi_gen2_context_host"), "--ignored",
                 "mld_lifecycle_tests::", "--nocapture"],
                check=True, env=env, timeout=60,
            )


if __name__ == "__main__":
    main()
