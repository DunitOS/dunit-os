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
from check_userspace_elf import InvalidElf, MACHINES, check as check_elf
from image_profile import ROOT, load_profile
from pbc_github_source_profile import source_fetch_files, GLOBAL_BROWSER_ROOTS
from boot_image_validation import EFI, extract_fat, extract_iso, verify_efi_media
from check_kernel_elf import validate_bytes as check_kernel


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
    if not 0 < count <= (len(data)-12)//8:
        raise ValueError("invalid initrd entry count")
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
        if (not name.startswith("/") or any(part in ("", ".", "..") for part in name[1:].split("/"))
                or "\x00" in name or name in entries):
            raise ValueError(f"invalid/duplicate initrd path: {name}")
        entries[name] = data[offset:offset + size]
        offset += size
    if offset != len(data):
        raise ValueError("trailing initrd bytes")
    return entries


def check_native(data: bytes, architecture: str, *, allow_dynamic: bool = False) -> None:
    check_elf(data, allow_dynamic=allow_dynamic, architecture=architecture)


def verify_musl_runtime(entries: dict[str, bytes], architecture: str = "x86_64") -> None:
    interpreter = f"/system/lib/ld-musl-{architecture}.so.1"
    for path in (LIBC_SO, interpreter):
        if path not in entries:
            raise ValueError(f"missing dynamic runtime: {path}")
    runtime = entries[interpreter]
    if runtime != entries[LIBC_SO]:
        raise ValueError(f"{interpreter} differs from {LIBC_SO}")
    try:
        check_native(runtime, architecture, allow_dynamic=True)
    except InvalidElf as error:
        raise ValueError(f"invalid dynamic runtime {interpreter}: {error}") from error

    kind, _, _, entry, phoff = struct.unpack_from("<HHIQQ", runtime, 16)
    if kind != ET_DYN or not entry:
        raise ValueError(f"{interpreter} must be ET_DYN with a loader entry point")
    phsize, phnum = struct.unpack_from("<HH", runtime, 54)
    loads = []
    dynamic_segments = []
    for index in range(phnum):
        p_type, _, offset, address, _, filesz = struct.unpack_from(
            "<IIQQQQ", runtime, phoff + index * phsize
        )
        if p_type == PT_INTERP:
            raise ValueError(f"{interpreter} requests another interpreter")
        if p_type == PT_DYNAMIC:
            dynamic_segments.append((offset, address, filesz))
        elif p_type == PT_LOAD:
            loads.append((offset, address, filesz))

    if len(dynamic_segments) != 1:
        raise ValueError(f"{interpreter} needs one PT_DYNAMIC segment")
    offset, address, size = dynamic_segments[0]
    if not any(
        start <= offset and offset + size <= start + length
        and address - vaddr == offset - start
        for start, vaddr, length in loads
    ):
        raise ValueError(f"{interpreter} has an unmapped dynamic table")
    tag_format = "<qQ"
    if size % struct.calcsize(tag_format):
        raise ValueError(f"{interpreter} has a misaligned dynamic table")
    for tag, _ in struct.iter_unpack(tag_format, memoryview(runtime)[offset:offset + size]):
        if tag == DT_NULL:
            return
        if tag == DT_NEEDED:
            raise ValueError(f"{interpreter} has an external DT_NEEDED dependency")
    raise ValueError(f"{interpreter} has an unterminated dynamic table")


def verify_relocatable(data: bytes, architecture: str) -> None:
    # Relocatable linker inputs have no executable entry or GNU_STACK program
    # header. Validate their native ELF identity separately from programs.
    if len(data) < 64 or data[:7] != b"\x7fELF\x02\x01\x01":
        raise ValueError("invalid native relocatable ELF")
    kind, machine, version = struct.unpack_from("<HHI", data, 16)
    shoff, = struct.unpack_from("<Q", data, 40)
    flags, ehsize, _, phnum, shsize, shnum, _ = struct.unpack_from("<IHHHHHH", data, 48)
    if (kind != 1 or machine != MACHINES[architecture] or version != 1 or flags
            or ehsize != 64 or phnum or shsize != 64 or not shnum
            or shoff > len(data) or shnum*shsize > len(data)-shoff):
        raise ValueError(f"invalid {architecture} native linker object")


def verify_static_library(data: bytes, architecture: str) -> None:
    # Standalone sysroot libraries must be ordinary ar archives (not thin
    # references to producer files). Validate every object member.
    if not data.startswith(b"!<arch>\n"):
        raise ValueError("invalid native static library")
    offset, objects = 8, 0
    while offset < len(data):
        if len(data)-offset < 60 or data[offset+58:offset+60] != b"`\n":
            raise ValueError("invalid static library member header")
        name = data[offset:offset+16].rstrip()
        size_field = data[offset+48:offset+58].strip()
        if not size_field.isdigit():
            raise ValueError("invalid static library member size")
        size = int(size_field)
        at = offset+60
        offset = at+size+(size&1)
        if offset > len(data):
            raise ValueError("truncated static library member")
        if name in (b"/", b"//", b"/SYM64/", b"__.SYMDEF", b"__.SYMDEF SORTED"):
            continue # symbol and long-name tables, not object members
        member = memoryview(data)[at:at+size]
        if name.startswith(b"#1/"):  # BSD extended name
            count = name[3:]
            if not count.isdigit() or int(count) >= size:
                raise ValueError("invalid extended library member name")
            member = member[int(count):]
        verify_relocatable(member, architecture)
        objects += 1
    if not objects:
        raise ValueError("empty native static library")


def verify_link_inputs(entries: dict[str, bytes], architecture: str) -> None:
    for path, data in entries.items():
        if not path.startswith(("/system/lib/", "/system/tcc/")):
            continue
        try:
            if path.endswith(".a"):
                verify_static_library(data, architecture)
            elif path.endswith(".o"):
                verify_relocatable(data, architecture)
            elif path.endswith(".so") and path != LIBC_SO:
                check_native(data, architecture, allow_dynamic=True)
        except ValueError as error:
            raise ValueError(f"{path}: {error}") from error


def verify_entries(entries: dict[str, bytes], name: str, architecture: str = "x86_64", *,
                   pbc_github_source_fetch_v1: bool = False) -> None:
    profile = load_profile(name, architecture,
                           pbc_github_source_fetch_v1=pbc_github_source_fetch_v1)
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
    boot_manifests = {f"/system/boot-services/{service}" for service in profile.get("boot_services", [])}
    sealed = source_fetch_files(ROOT) if pbc_github_source_fetch_v1 else {}
    if boot_services != boot_manifests | sealed.keys():
        raise ValueError("boot service manifests/source data do not match the profile")
    if pbc_github_source_fetch_v1:
        if GLOBAL_BROWSER_ROOTS in entries:
            raise ValueError("PBC trust must not activate a global/browser CA store")
        if any(entries[path] != expected for path, expected in sealed.items()):
            raise ValueError("immutable PBC source-fetch data mismatch")
    libexec = {path for path in entries if path.startswith("/system/libexec/")}
    if libexec != {f"/system/libexec/{name}" for name in profile.get("libexec", [])}:
        raise ValueError("boot service executables do not match the profile")
    if not profile["desktop"]:
        allowed = expected | libexec | boot_services | {"/assets/exec-path", "/system/share/dunit-image.json"}
        if boot_services:
            allowed.add("/system/share/network/defaults.toml")
        if set(entries) != allowed:
            raise ValueError(f"unexpected Minimal payload: {set(entries)-allowed}")
    else:
        for required in ("/system/share/dwm/default.toml", "/system/bin/tcc", "/system/bin/lua"):
            if required not in entries:
                raise ValueError(f"missing desktop payload: {required}")
    # Validate actual executable bytes as well as profile membership; this
    # catches accidentally stale, cross-target or corrupted staged programs.
    programs = expected | libexec | {path for path in entries if path.startswith("/system/bin/")}
    for path in sorted(programs):
        try:
            check_native(entries[path], architecture)
        except InvalidElf as error:
            raise ValueError(f"{path}: invalid native {architecture} program: {error}") from error
    if profile["toolchain"]:
        verify_musl_runtime(entries, architecture)
        verify_link_inputs(entries, architecture)
    if profile["desktop"]:
        desktop = tomllib.loads(entries["/system/share/dwm/default.toml"].decode())
        # Fail the release image when a configured bundled resource is absent,
        # rather than silently presenting the compositor's fallback wallpaper.
        for section, key in (("desktop", "wallpaper"), ("desktop", "sdk_theme"), ("shell", "stylesheet")):
            path = desktop.get(section, {}).get(key)
            if path and (path not in entries or not entries[path]):
                raise ValueError(f"configured desktop resource missing: {section}.{key}={path}")
        for app_id, app in desktop.get("application", {}).items():
            executable = app.get("exec", f"/app/{app_id}")
            if executable not in entries:
                raise ValueError(f"configured desktop application missing: {executable}")
    # Sealed DCRT/route bytes are not TOML service manifests.
    for path in services | boot_manifests:
        for line in entries[path].decode().splitlines():
            if line.strip().startswith("exec ="):
                executable = line.split("=", 1)[1].strip().strip('"')
                if executable not in entries:
                    raise ValueError(f"service executable missing: {executable}")


def verify_installer(esp: Path, live: bytes, kernel: bytes, loader: bytes, architecture: str,
                     dest: Path) -> None:
    name, _ = EFI[architecture]
    for path, output, expected in (
        ("::/boot/initrd.img", "installed-initrd.img", live),
        ("::/boot/kernel.elf", "installed-kernel.elf", kernel),
        (f"::/EFI/BOOT/{name}", f"installed-{name}", loader),
    ):
        if extract_fat(esp, path, dest / output) != expected:
            raise ValueError(f"Live and installed image payloads differ: {path}")


def check_iso(iso: Path, profile: str, *, pbc_github_source_fetch_v1: bool = False) -> None:
    # Production releases are still x86_64 only. ARM bootstrap validation
    # is intentionally separate, and never treats an early kernel as a release.
    with tempfile.TemporaryDirectory(prefix="dunit-image-") as folder:
        dest = Path(folder)
        live = extract_iso(iso, "/boot/root-archive.bin", dest / "initrd.img")
        kernel = extract_iso(iso, "/boot/kernel.elf", dest / "kernel.elf")
        config = extract_iso(iso, "/boot/limine/limine.conf", dest / "limine.conf")
        extract_iso(iso, "/boot/installer-esp.img", dest / "installer.img")
        entries = read_archive(live)
        verify_entries(entries, profile, pbc_github_source_fetch_v1=pbc_github_source_fetch_v1)
        check_kernel(kernel)
        if config != (ROOT / load_profile(profile)["boot_config"]).read_bytes():
            raise ValueError("release boot configuration mismatch")
        loaders = verify_efi_media(iso, dest, ("x86_64",))
        verify_installer(dest / "installer.img", live, kernel, loaders["x86_64"], "x86_64", dest)
        print(f"[IMAGE] {iso.name}: {profile} verified; {len(entries)} files, "
              f"{len(live)} initrd bytes; installer kernel, archive and EFI match")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso", type=Path)
    parser.add_argument("profile", choices=("dwm", "minimal"))
    parser.add_argument("--pbc-github-source-fetch-v1", action="store_true")
    args = parser.parse_args()
    check_iso(args.iso, args.profile, pbc_github_source_fetch_v1=args.pbc_github_source_fetch_v1)
