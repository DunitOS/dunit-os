#!/usr/bin/env python3
"""Verify the Live ISO and its embedded installer carry the same image profile."""
from __future__ import annotations
import argparse
import json
from pathlib import Path
import struct
import subprocess
import tempfile
import tomllib
from check_userspace_elf import InvalidElf, check as check_elf
from image_profile import ROOT, load_profile


LIBC_SO = "/system/lib/libc.so"
MUSL_INTERPRETER = "/system/lib/ld-musl-x86_64.so.1"
ET_DYN = 3
PT_LOAD = 1
PT_DYNAMIC = 2
PT_INTERP = 3
DT_NULL = 0
DT_NEEDED = 1


def read_archive(data: bytes) -> dict[str, bytes]:
    if len(data) < 12 or data[:8] != b"DUNITRD1":
        raise ValueError("invalid initrd header")
    count, = struct.unpack_from("<I", data, 8)
    offset = 12
    entries = {}
    for _ in range(count):
        if offset + 8 > len(data):
            raise ValueError("truncated initrd entry")
        namesize, size = struct.unpack_from("<II", data, offset)
        offset += 8
        if not namesize or offset + namesize + size > len(data):
            raise ValueError("truncated initrd payload")
        name = data[offset:offset + namesize].decode("utf-8")
        offset += namesize
        if not name.startswith("/") or ".." in name.split("/") or name in entries:
            raise ValueError(f"invalid/duplicate initrd path: {name}")
        entries[name] = data[offset:offset + size]
        offset += size
    if offset != len(data):
        raise ValueError("trailing initrd bytes")
    return entries


def verify_musl_runtime(entries: dict[str, bytes]) -> None:
    for path in (LIBC_SO, MUSL_INTERPRETER):
        if path not in entries:
            raise ValueError(f"missing dynamic runtime: {path}")
    runtime = entries[MUSL_INTERPRETER]
    if runtime != entries[LIBC_SO]:
        raise ValueError(f"{MUSL_INTERPRETER} differs from {LIBC_SO}")
    try:
        check_elf(runtime, allow_dynamic=True)
    except InvalidElf as error:
        raise ValueError(f"invalid dynamic runtime {MUSL_INTERPRETER}: {error}") from error

    kind, _, _, entry, phoff = struct.unpack_from("<HHIQQ", runtime, 16)
    if kind != ET_DYN or not entry:
        raise ValueError(f"{MUSL_INTERPRETER} must be ET_DYN with a loader entry point")
    phsize, phnum = struct.unpack_from("<HH", runtime, 54)
    loads = []
    dynamic_segments = []
    for index in range(phnum):
        p_type, _, offset, address, _, filesz = struct.unpack_from(
            "<IIQQQQ", runtime, phoff + index * phsize
        )
        if p_type == PT_INTERP:
            raise ValueError(f"{MUSL_INTERPRETER} requests another interpreter")
        if p_type == PT_DYNAMIC:
            dynamic_segments.append((offset, address, filesz))
        elif p_type == PT_LOAD:
            loads.append((offset, address, filesz))

    if len(dynamic_segments) != 1:
        raise ValueError(f"{MUSL_INTERPRETER} needs one PT_DYNAMIC segment")
    offset, address, size = dynamic_segments[0]
    if not any(
        start <= offset and offset + size <= start + length
        and address - vaddr == offset - start
        for start, vaddr, length in loads
    ):
        raise ValueError(f"{MUSL_INTERPRETER} has an unmapped dynamic table")
    tag_format = "<qQ"
    if size % struct.calcsize(tag_format):
        raise ValueError(f"{MUSL_INTERPRETER} has a misaligned dynamic table")
    for tag, _ in struct.iter_unpack(tag_format, memoryview(runtime)[offset:offset + size]):
        if tag == DT_NULL:
            return
        if tag == DT_NEEDED:
            raise ValueError(f"{MUSL_INTERPRETER} has an external DT_NEEDED dependency")
    raise ValueError(f"{MUSL_INTERPRETER} has an unterminated dynamic table")


def verify_entries(entries: dict[str, bytes], name: str) -> None:
    profile = load_profile(name)
    if json.loads(entries["/system/share/dunit-image.json"]) != profile:
        raise ValueError("image metadata does not match the selected profile")
    expected = {f"/app/{app}" for app in profile["apps"] + profile.get("c_apps", [])}
    actual = {path for path in entries if path.startswith("/app/")}
    if actual != expected:
        raise ValueError(f"application mismatch: missing={expected-actual}, unexpected={actual-expected}")
    services = {path for path in entries if path.startswith("/system/services/")}
    if services != {f"/system/services/{service}" for service in profile["services"]}:
        raise ValueError("service manifests do not match the profile")
    boot_services = {path for path in entries if path.startswith("/system/boot-services/")}
    if boot_services != {f"/system/boot-services/{service}" for service in profile.get("boot_services", [])}:
        raise ValueError("boot service manifests do not match the profile")
    libexec = {path for path in entries if path.startswith("/system/libexec/")}
    if libexec != {f"/system/libexec/{name}" for name in profile.get("libexec", [])}:
        raise ValueError("boot service executables do not match the profile")
    if not profile["desktop"]:
        allowed = expected | {"/assets/exec-path", "/system/share/dunit-image.json"}
        if set(entries) != allowed:
            raise ValueError(f"unexpected Minimal payload: {set(entries)-allowed}")
    else:
        for required in ("/system/share/dwm/default.toml", "/system/bin/tcc", "/system/bin/lua"):
            if required not in entries:
                raise ValueError(f"missing desktop payload: {required}")
    if profile["toolchain"]:
        verify_musl_runtime(entries)
    if profile["desktop"]:
        desktop = tomllib.loads(entries["/system/share/dwm/default.toml"].decode())
        for app_id, app in desktop.get("application", {}).items():
            executable = app.get("exec", f"/app/{app_id}")
            if executable not in entries:
                raise ValueError(f"configured desktop application missing: {executable}")
    for path in services | boot_services:
        for line in entries[path].decode().splitlines():
            if line.strip().startswith("exec ="):
                executable = line.split("=", 1)[1].strip().strip('"')
                if executable not in entries:
                    raise ValueError(f"service executable missing: {executable}")


def check_iso(iso: Path, profile: str) -> None:
    with tempfile.TemporaryDirectory(prefix="dunit-image-") as folder:
        dest = Path(folder)
        for source, output in (("/boot/root-archive.bin", "initrd.img"),
                               ("/boot/limine/limine.conf", "limine.conf"),
                               ("/boot/installer-esp.img", "installer.img")):
            subprocess.run(["xorriso", "-osirrox", "on", "-indev", str(iso),
                            "-extract", source, str(dest / output)], check=True,
                           stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        live = (dest / "initrd.img").read_bytes()
        entries = read_archive(live)
        verify_entries(entries, profile)
        if (dest / "limine.conf").read_bytes() != (ROOT / load_profile(profile)["boot_config"]).read_bytes():
            raise ValueError("release boot configuration mismatch")
        subprocess.run(["mcopy", "-i", str(dest / "installer.img"),
                        "::/boot/initrd.img", str(dest / "installed-initrd.img")], check=True)
        if (dest / "installed-initrd.img").read_bytes() != live:
            raise ValueError("Live and installed image payloads differ")
        print(f"[IMAGE] {iso.name}: {profile} verified; {len(entries)} files, "
              f"{len(live)} initrd bytes; installer payload matches")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso", type=Path)
    parser.add_argument("profile", choices=("dwm", "minimal"))
    args = parser.parse_args()
    check_iso(args.iso, args.profile)
