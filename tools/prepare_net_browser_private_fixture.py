#!/usr/bin/env python3
"""Stage a new private HTTPS session test overlay, never a release payload."""
import argparse
from pathlib import Path
from shutil import copyfile
from struct import unpack_from

ROOT = Path(__file__).resolve().parents[1]
BOOT = Path("system/boot-services")
EXEC = Path("system/libexec/net_browser_private_fixture")
MANIFEST = BOOT / "zz-browser-private-fixture.toml"
CASE = BOOT / "browser-private-fixture.case"
ROOTS = BOOT / "browser-private-fixture-roots.dcrt"
IPV4 = BOOT / "netd-ipv4.conf"
FIXTURE = ROOT / "tests/fixtures"
DEVELOPMENT = FIXTURE / "net-browser/system"
CASES = ("fetch", "missing-trust", "close")


def prepare(worker: Path, case: str, output: Path) -> None:
    if case not in CASES:
        raise ValueError(f"unknown private browser fixture case: {case}")
    if not worker.is_file() or worker.is_symlink() or worker.stat().st_size > 16 * 1024 * 1024:
        raise ValueError("specify the separately built fixture executable")
    with worker.open("rb") as file:
        header = file.read(64)
    if (len(header) != 64 or header[:7] != b"\x7fELF\x02\x01\x01"
            or unpack_from("<HH", header, 16) != (2, 62)):
        raise ValueError("expected an x86-64 ELF executable")

    # Existing paths (including links) must not be used, preventing overlap
    # with a stock staging directory or the existing developer suite.
    output.mkdir()
    (output / BOOT).mkdir(parents=True)
    (output / EXEC.parent).mkdir(parents=True)
    copyfile(worker, output / EXEC)
    copyfile(FIXTURE / "net-browser-private" / MANIFEST, output / MANIFEST)
    (output / CASE).write_text(case + "\n", encoding="ascii")
    copyfile(DEVELOPMENT / "boot-services/netd-ipv4.conf", output / IPV4)
    if case == "fetch":
        copyfile(DEVELOPMENT / "etc/ssl/roots.dcrt", output / ROOTS)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--case", choices=CASES, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    prepare(args.worker, args.case, args.output)


if __name__ == "__main__":
    main()
