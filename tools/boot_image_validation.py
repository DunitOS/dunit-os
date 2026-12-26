"""Read-only validation of architecture-specific EFI payloads and ISO boot media."""
from pathlib import Path
import os
import re
import struct
import subprocess

EFI = {"x86_64": ("BOOTX64.EFI", 0x8664),
       "aarch64": ("BOOTAA64.EFI", 0xaa64)}
MAX_BOOT_IMAGE_BYTES = 64 * 1024 * 1024


def check_efi(data: bytes, architecture: str) -> None:
    name, machine = EFI[architecture]
    def require(condition, reason):
        if not condition:
            raise ValueError(f"{name}: {reason}")
    require(len(data) >= 64 and data[:2] == b"MZ", "missing DOS header")
    pe, = struct.unpack_from("<I", data, 0x3c)
    require(64 <= pe <= len(data) - 24 and data[pe:pe+4] == b"PE\0\0",
            "invalid PE signature or offset")
    actual, sections = struct.unpack_from("<HH", data, pe+4)
    optional_size, = struct.unpack_from("<H", data, pe+20)
    optional = pe+24
    require(actual == machine, f"wrong EFI machine {actual:#x}")
    require(0 < sections <= 96 and optional_size >= 112
            and optional + optional_size + sections * 40 <= len(data), "invalid PE section table")
    magic, = struct.unpack_from("<H", data, optional)
    entry, = struct.unpack_from("<I", data, optional+16)
    image_size, header_size = struct.unpack_from("<II", data, optional+56)
    subsystem, = struct.unpack_from("<H", data, optional+68)
    require(magic == 0x20b and subsystem == 10, "expected PE32+ EFI application")
    require(0 < entry < image_size and 0 < header_size <= len(data), "invalid PE entry/image bounds")
    found = False
    for i in range(sections):
        at = optional + optional_size + i*40
        virtual_size, address, raw_size, raw_at = struct.unpack_from("<IIII", data, at+8)
        flags, = struct.unpack_from("<I", data, at+36)
        require(address <= image_size and virtual_size <= image_size-address,
                "PE section outside virtual image")
        require(raw_at <= len(data) and raw_size <= len(data)-raw_at,
                "PE section outside file")
        if flags & 0x20000000 and address <= entry < address+min(virtual_size, raw_size):
            found = True
    require(found, "entry not in file-backed executable PE section")


def extract_iso(iso: Path, source: str, dest: Path) -> bytes:
    subprocess.run(["xorriso", "-osirrox", "on", "-indev", str(iso),
                    "-extract", source, str(dest)], check=True,
                   stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    return dest.read_bytes()


def extract_fat(image: Path, source: str, dest: Path) -> bytes:
    subprocess.run(["mcopy", "-i", str(image), source, str(dest)], check=True,
                   stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    return dest.read_bytes()


def verify_efi_media(iso: Path, scratch: Path, architectures: tuple[str, ...]) -> dict[str, bytes]:
    """Check the actual El Torito EFI boot image, not just files in the ISO tree."""
    report = subprocess.run(["xorriso", "-indev", str(iso), "-report_el_torito", "plain"],
                            check=True, capture_output=True, text=True, env={**os.environ, "LC_ALL": "C"})
    records = re.findall(r"^El Torito boot img\s*:\s+\d+\s+UEFI\s+y\s+none\s+\S+\s+\S+\s+(\d+)\s+(\d+)\s*$",
                         report.stdout, re.MULTILINE)
    if len(records) != 1:
        raise ValueError("expected exactly one bootable El Torito UEFI FAT image")
    sectors, lba = map(int, records[0])
    offset, size = lba*2048, sectors*512
    if not 0 < size <= MAX_BOOT_IMAGE_BYTES or offset + size > iso.stat().st_size:
        raise ValueError("El Torito EFI payload lies outside bounded ISO extent")
    with iso.open("rb") as stream:
        stream.seek(offset)
        data = stream.read(size)
    if len(data) != size:
        raise ValueError("truncated El Torito EFI image")
    boot_fat = scratch / "actual-el-torito-fat.img"
    boot_fat.write_bytes(data)
    loaders = {}
    for arch in architectures:
        name, _ = EFI[arch]
        exposed = extract_iso(iso, f"/EFI/BOOT/{name}", scratch / f"iso-{name}")
        embedded = extract_fat(boot_fat, f"::/EFI/BOOT/{name}", scratch / f"fat-{name}")
        check_efi(exposed, arch)
        check_efi(embedded, arch)
        if exposed != embedded:
            raise ValueError(f"{name}: El Torito loader differs from exposed ISO loader")
        loaders[arch] = exposed
    return loaders
