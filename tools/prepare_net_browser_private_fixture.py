#!/usr/bin/env python3
"""Stage a new private HTTPS session test overlay, never a release payload."""
import argparse
import hashlib
import json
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
BRIDGE_CASES = ("fetch", "missing-trust", "close")
VIEWER_CASES = ("viewer-fetch", "viewer-close")
CASES = BRIDGE_CASES + VIEWER_CASES
VIEWER_PROOF = BOOT / "browser-private-viewer-v1.json"
COMPOSITOR = EXEC.parent / "net_browser_private_compositor"
VIEWER = EXEC.parent / "net_browser_private_viewer"
ORDINARY_GUI_SERVICE = "/system/services/gui-server.toml"


def asset_path(path: Path) -> str:
    return "/" + path.as_posix()


def is_x86_elf(data: bytes) -> bool:
    return (len(data) >= 64 and data[:7] == b"\x7fELF\x02\x01\x01"
            and unpack_from("<HH", data, 16) == (2, 62))


def viewer_identity(case: str, binaries: dict[Path, bytes]) -> bytes:
    return (json.dumps({
        "version": 1, "case": case,
        "binaries": {asset_path(path): hashlib.sha256(data).hexdigest() for path, data in binaries.items()},
    }, sort_keys=True) + "\n").encode("ascii")


def validate_viewer_identity(entries: dict[str, bytes], case: str) -> None:
    binaries = {path: entries.get(asset_path(path), b"") for path in (EXEC, COMPOSITOR, VIEWER)}
    if (case not in VIEWER_CASES or not all(is_x86_elf(data) for data in binaries.values())
            or entries.get(asset_path(VIEWER_PROOF)) != viewer_identity(case, binaries)):
        raise ValueError("private Viewer requires the exact three sealed fixture binaries and identity")


def viewer_overlay_case(entries: dict[str, bytes], profile: str, config: str | None) -> str | None:
    raw_case = entries.get(asset_path(CASE), b"")
    special = {asset_path(path) for path in (VIEWER_PROOF, COMPOSITOR, VIEWER)}
    if not (special & entries.keys() or raw_case.startswith(b"viewer-")):
        return None
    if profile != "dwm" or not config or Path(config).read_bytes() != (ROOT / "limine_dwm.conf").read_bytes():
        raise ValueError("private Viewer overlay requires the canonical disposable DWM build")
    case = raw_case.decode("ascii").removesuffix("\n")
    validate_viewer_identity(entries, case)
    expected = {
        CASE: (case + "\n").encode("ascii"),
        MANIFEST: (FIXTURE / "net-browser-private" / MANIFEST).read_bytes(),
        IPV4: (DEVELOPMENT / "boot-services/netd-ipv4.conf").read_bytes(),
    }
    if case == "viewer-fetch":
        expected[ROOTS] = (DEVELOPMENT / "etc/ssl/roots.dcrt").read_bytes()
    if (set(entries) != special | {asset_path(path) for path in (*expected, EXEC)}
            or any(entries[asset_path(path)] != value for path, value in expected.items())):
        raise ValueError("private Viewer overlay paths or boot authorization are not exact")
    return case


def read_fixture_elf(path: Path) -> bytes:
    if not path.is_file() or path.is_symlink() or path.stat().st_size > 16 * 1024 * 1024:
        raise ValueError("specify the separately built fixture executable")
    data = path.read_bytes()
    if not is_x86_elf(data):
        raise ValueError("expected an x86-64 ELF executable")
    return data


def prepare(worker: Path, case: str, output: Path, *, compositor=None, viewer=None) -> None:
    if case not in CASES:
        raise ValueError(f"unknown private browser fixture case: {case}")
    binaries = {EXEC: read_fixture_elf(worker)}
    if case in VIEWER_CASES:
        if compositor is None or viewer is None:
            raise ValueError("private Viewer cases require both fixture GUI binaries")
        binaries[COMPOSITOR] = read_fixture_elf(compositor)
        binaries[VIEWER] = read_fixture_elf(viewer)
    elif compositor is not None or viewer is not None:
        raise ValueError("private bridge cases do not accept fixture GUI binaries")
    # Existing paths (including links) must not be used, preventing overlap
    # with a stock staging directory or the existing developer suite.
    output.mkdir()
    (output / BOOT).mkdir(parents=True)
    (output / EXEC.parent).mkdir(parents=True)
    for path, data in binaries.items():
        (output / path).write_bytes(data)
    if case in VIEWER_CASES:
        (output / VIEWER_PROOF).write_bytes(viewer_identity(case, binaries))
    copyfile(FIXTURE / "net-browser-private" / MANIFEST, output / MANIFEST)
    (output / CASE).write_text(case + "\n", encoding="ascii")
    copyfile(DEVELOPMENT / "boot-services/netd-ipv4.conf", output / IPV4)
    if case in ("fetch", "viewer-fetch"):
        copyfile(DEVELOPMENT / "etc/ssl/roots.dcrt", output / ROOTS)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--case", choices=CASES, required=True)
    parser.add_argument("--compositor", type=Path)
    parser.add_argument("--viewer", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    prepare(args.worker, args.case, args.output, compositor=args.compositor, viewer=args.viewer)


if __name__ == "__main__":
    main()
