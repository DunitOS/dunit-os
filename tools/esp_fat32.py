"""Read-back for a newly formatted regular disk's boot ESP. No device writes."""

from dataclasses import dataclass
import hashlib
from pathlib import Path
import stat
import struct
import subprocess
import zlib

SECTOR = 512
FAT32_MIN_CLUSTERS = 65_525
FAT32_MAX_CLUSTERS = 0x0FFF_FFEE
STAGE3_PATH = '::/boot/limine/limine-bios.sys'
_GPT_ARRAY_SECTORS = 32


def require_regular(path: Path) -> int:
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode) or path.resolve().is_relative_to('/dev'):
        raise RuntimeError('verified boot ESP requires a new regular disk image')
    return info.st_size


def _read(stream, offset: int, length: int) -> bytes:
    stream.seek(offset)
    data = stream.read(length)
    if len(data) != length:
        raise RuntimeError('short read while verifying the installed boot disk')
    return data


@dataclass(frozen=True)
class Fat32Geometry:
    sectors_per_cluster: int
    reserved: int
    fat_sectors: int
    total_sectors: int
    root_cluster: int
    backup_sector: int
    data_clusters: int


def fat32_geometry(boot: bytes, start: int, span: int, expected_cluster: int) -> Fat32Geometry:
    if len(boot) != SECTOR or boot[510:512] != b'\x55\xaa':
        raise RuntimeError('missing installed ESP FAT boot sector')
    u16 = lambda i: struct.unpack_from('<H', boot, i)[0]
    u32 = lambda i: struct.unpack_from('<I', boot, i)[0]
    bps, spc, reserved, fats = u16(11), boot[13], u16(14), boot[16]
    total, length, root, backup, track = u32(32), u32(36), u32(44), u16(50), u16(24)
    if (bps != SECTOR or spc not in (1, 2, 4, 8, 16, 32, 64, 128)
            or reserved < 2 or fats != 2 or u16(17) or u16(19) or u16(22)
            or u16(40) or u16(42) or u32(28) not in (0, start)
            or boot[82:90] != b'FAT32   ' or not 1 <= track <= 63
            or not 0 < total <= span or not 0 <= span - total < track
            or (span != total and total % track != 0)
            or not length or reserved + fats * length >= total or not 0 < backup < reserved):
        raise RuntimeError('invalid FAT32 BPB or volume bounds in installed ESP')
    clusters = (total - reserved - fats * length) // spc
    if not FAT32_MIN_CLUSTERS <= clusters <= FAT32_MAX_CLUSTERS:
        raise RuntimeError(f'installed ESP has {clusters} clusters, not FAT32 by cluster count')
    if spc != expected_cluster:
        raise RuntimeError('formatter ignored the installed ESP cluster size')
    if length * (SECTOR // 4) < clusters + 2 or not 2 <= root < clusters + 2:
        raise RuntimeError('invalid FAT32 table capacity or root cluster in installed ESP')
    return Fat32Geometry(spc, reserved, length, total, root, backup, clusters)


def verify_fat32_image(path: Path, start: int, span: int, cluster: int) -> Fat32Geometry:
    if start < 0 or span <= 0 or (start + span) * SECTOR > require_regular(path):
        raise RuntimeError('installed ESP extends outside regular disk image')
    with path.open('rb') as stream:
        boot = _read(stream, start * SECTOR, SECTOR)
        geom = fat32_geometry(boot, start, span, cluster)
        backup = _read(stream, (start + geom.backup_sector) * SECTOR, SECTOR)
        if backup[:90] != boot[:90] or backup[510:512] != boot[510:512]:
            raise RuntimeError('installed ESP FAT32 backup BPB differs')
        fat_offset = (start + geom.reserved) * SECTOR
        fat_bytes = geom.fat_sectors * SECTOR
        same_fat = True
        for at in range(0, fat_bytes, 64 * 1024):
            length = min(64 * 1024, fat_bytes - at)
            if _read(stream, fat_offset + at, length) != _read(stream, fat_offset + fat_bytes + at, length):
                same_fat = False
                break
        if not same_fat:
            raise RuntimeError('installed ESP FAT32 copies differ')
        next_cluster, = struct.unpack('<I', _read(stream, fat_offset + geom.root_cluster * 4, 4))
        next_cluster &= 0x0FFF_FFFF
        if not (0x0FFF_FFF8 <= next_cluster <= 0x0FFF_FFFF
                or 2 <= next_cluster < geom.data_clusters + 2 and next_cluster != geom.root_cluster):
            raise RuntimeError('installed ESP FAT32 root directory is not allocated')
    return geom


def verify_stage3(fat_image: str, expected: Path) -> str:
    content = expected.read_bytes()
    if not content:
        raise RuntimeError('missing packaged Limine BIOS Stage 3')
    try:
        actual = subprocess.run(['mcopy', '-i', fat_image, STAGE3_PATH, '-'],
                                check=True, capture_output=True, timeout=15).stdout
    except (subprocess.SubprocessError, OSError) as exc:
        raise RuntimeError('cannot read Limine BIOS Stage 3 in the installed ESP') from exc
    digest = hashlib.sha256(actual).digest()
    if len(actual) != len(content) or digest != hashlib.sha256(content).digest():
        raise RuntimeError('installed ESP Limine BIOS Stage 3 read-back differs')
    return digest.hex()


@dataclass(frozen=True)
class GptReceipt:
    protected: tuple[bytes, bytes]
    identity: tuple


def capture_gpt(path: Path, expected_ranges: dict[int, tuple[int, int]]) -> GptReceipt:
    size = require_regular(path)
    if size % SECTOR or size < (3 + 2 * _GPT_ARRAY_SECTORS) * SECTOR:
        raise RuntimeError('invalid installed GPT disk size')
    last = size // SECTOR - 1
    with path.open('rb') as stream:
        primary_span = _read(stream, 0, (2 + _GPT_ARRAY_SECTORS) * SECTOR)
        backup_span = _read(stream, (last - _GPT_ARRAY_SECTORS) * SECTOR,
                            (1 + _GPT_ARRAY_SECTORS) * SECTOR)

        def header(current, alternate, minimum_table, maximum_table):
            raw = _read(stream, current * SECTOR, SECTOR)
            signature, revision, length, header_crc = struct.unpack_from('<8sIII', raw)
            here, other, first, final = struct.unpack_from('<QQQQ', raw, 24)
            table_sector, entries, entry_size, entry_crc = struct.unpack_from('<QIII', raw, 72)
            if (signature != b'EFI PART' or revision != 0x10000 or not 92 <= length <= SECTOR
                    or (here, other) != (current, alternate) or not 34 <= first <= final <= last - 33
                    or not 1 <= entries <= 128 or entry_size != 128
                    or not minimum_table <= table_sector <= maximum_table
                    or table_sector + (entries * entry_size + SECTOR - 1) // SECTOR > maximum_table + 1):
                raise RuntimeError('installed GPT header or entry array out of bounds')
            check = bytearray(raw[:length]); check[16:20] = bytes(4)
            entry_bytes = _read(stream, table_sector * SECTOR, entries * entry_size)
            if zlib.crc32(check) != header_crc or zlib.crc32(entry_bytes) != entry_crc:
                raise RuntimeError('installed GPT CRC check failed')
            occupied = []
            for i in range(entries):
                entry = entry_bytes[i * 128:(i + 1) * 128]
                if any(entry[:16]):
                    if not any(entry[16:32]):
                        raise RuntimeError('installed GPT occupied entry lacks an identity')
                    begin, end = struct.unpack_from('<QQ', entry, 32)
                    if not first <= begin <= end <= final:
                        raise RuntimeError('installed GPT partition lies outside usable LBAs')
                    occupied.append((i + 1, entry, begin, end - begin + 1))
            return first, final, raw[56:72], entry_bytes, tuple(occupied)

        p = header(1, last, 2, 33)
        b = header(last, 1, last - 32, last - 1)
    if (primary_span[510:512] != b'\x55\xaa' or p != b
            or {i: (start, count) for i, _, start, count in p[-1]} != expected_ranges
            or not p[-1] or p[-1][0][1][:16] != bytes.fromhex('28732ac11ff8d211ba4b00a0c93ec93b')):
        raise RuntimeError('installed GPT copies or expected ESP partition differ')
    # The bootloader may shrink the empty GPT entry table to store BIOS Stage 2;
    # it may not alter the disk identity, usable LBAs or occupied entries.
    return GptReceipt((primary_span, backup_span), p[:3] + (p[-1],))
