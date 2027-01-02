#!/usr/bin/env python3
"""Package opt-in protected installed Minimal installer payloads (regular files)."""
from __future__ import annotations

import argparse
import hashlib
import os
from pathlib import Path
import stat
import shutil
import subprocess
import struct
import tempfile
import zlib

from check_image_profile import read_archive, verify_entries
from image_profile import load_profile
from install_disk import (_dunitfs_geometry, _dunitfs_payload_blocks, _make_fat32,
                          _verify_packaged_esp, copy_boot_files, format_dunitfs,
                          require_tools, system_nodes, validate_payload, write_all)
from installed_system import load_installed_system
from pack_initrd import collect, pack

ROOT = Path(__file__).resolve().parents[1]
MIB = 1024 * 1024
SECTOR = 512
ESP_BYTES = 144 * MIB
SYSTEM_BYTES = 32 * MIB
SEED_BYTES = 1024 * 256
MANIFEST_BYTES = 512
MAGIC = b'DUNITPBCINSTALL1\0'
ASSET = '/assets/installer/'
SYSTEM_NAME = ASSET + 'protected-system.img'
SEED_NAME = ASSET + 'protected-data.seed'
MANIFEST_NAME = ASSET + 'protected.manifest'


def read_regular(path: Path, limit: int, *, exact: bool = False) -> bytes:
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, 'rb') as f:
        info = os.fstat(f.fileno())
        if (not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= limit
                or (exact and info.st_size != limit)):
            raise RuntimeError(f'invalid regular payload size: {path}')
        data = f.read(info.st_size + 1)
    if len(data) != info.st_size:
        raise RuntimeError(f'payload size changed: {path}')
    return data


def fresh_image(path: Path, size: int) -> None:
    with path.open('xb') as f:
        f.truncate(size)


def image_hash(path: Path, expected: int) -> bytes:
    with path.open('rb') as f:
        info = os.fstat(f.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_size != expected:
            raise RuntimeError('invalid packaged ESP size')
        h = hashlib.sha256()
        total = 0
        for chunk in iter(lambda: f.read(MIB), b''):
            h.update(chunk)
            total += len(chunk)
        if total != expected:
            raise RuntimeError('packaged ESP changed during hash')
        os.fsync(f.fileno())
    return h.digest()


def make_manifest(esp_hash: bytes, system: bytes, seed: bytes) -> bytes:
    if len(esp_hash) != 32 or len(system) != SYSTEM_BYTES or len(seed) != SEED_BYTES:
        raise RuntimeError('invalid protected payload geometry')
    out = bytearray(MANIFEST_BYTES)
    out[:17] = MAGIC
    struct.pack_into('<QQQ', out, 24, ESP_BYTES, SYSTEM_BYTES, SEED_BYTES)
    out[48:144] = esp_hash + hashlib.sha256(system).digest() + hashlib.sha256(seed).digest()
    return bytes(out)


def verify_seed(seed: bytes, directories: tuple[str, ...]) -> None:
    expected = set(system_nodes({}, directories))
    if len(seed) != SEED_BYTES:
        raise RuntimeError('invalid protected Data seed size')
    names = set()
    for offset in range(0, len(seed), 256):
        row = seed[offset:offset+256]
        if not row[0]:
            if any(row):
                raise RuntimeError('nonzero unused Data record')
            continue
        size, = struct.unpack_from('<H', row, 128)
        if (row[:4] != b'\x01\x02\xed\x01' or any(row[4:128])
                or any(row[130:132]) or not 0 < size <= 120
                or any(row[132+size:252])
                or struct.unpack_from('<I', row, 252)[0] != zlib.crc32(row[:252])):
            raise RuntimeError('Data seed is not a canonical directory-only table')
        name = row[132:132+size].decode('utf-8')
        if name not in expected or name in names:
            raise RuntimeError('unexpected/duplicate Data seed directory')
        names.add(name)
    if names != expected:
        raise RuntimeError('incomplete Data seed directories')


def make_seed(path: Path, directories: tuple[str, ...]) -> bytes:
    # Reuse the one existing DunitFS serializer, not a second wire encoder.
    fresh_image(path, 2 * MIB)
    sectors = 2 * MIB // SECTOR
    geom = _dunitfs_geometry(sectors, 3)
    format_dunitfs(path, 0, sectors, directories=directories, version=3)
    with path.open('rb') as f:
        f.seek((geom['slot0_start'] + geom['bitmap_blocks']) * SECTOR)
        seed = f.read(SEED_BYTES)
    verify_seed(seed, directories)
    return seed


def stock_entries(root: Path, archive: Path, config: Path) -> dict[str, bytes]:
    data = read_regular(archive, 32 * MIB)
    entries = read_archive(data)
    verify_entries(entries, 'minimal')
    current = collect(argparse.Namespace(profile='minimal', userspace_dir=root/'build/userspace',
        assets_dir=root/'assets', services_dir=root/'services', config=str(config),
        exclude=['gui/boot_blur.bmp'], overlay_dir=None))
    if pack(current) != data:
        raise RuntimeError('Live archive differs from current stock Minimal build')
    return entries


def make_esp(root: Path, config: Path, work: Path, rescue: bytes) -> Path:
    from boot_image_validation import extract_fat
    esp = work/'installer-esp.img'
    archive = work/'rescue-initrd.img'
    archive.write_bytes(rescue)
    fresh_image(esp, ESP_BYTES)
    sectors = ESP_BYTES // SECTOR
    _make_fat32(esp, 0, sectors, verify_regular_esp=True)
    copy_boot_files(root, str(esp), config, 'minimal', True, rescue_archive=archive)
    _verify_packaged_esp(esp, 0, sectors, str(esp), root)
    for i, (member, expected) in enumerate((
        ('::/EFI/BOOT/BOOTX64.EFI', root/'limine/BOOTX64.EFI'),
        ('::/boot/kernel.elf', root/'build/kernel.elf'),
        ('::/boot/initrd.img', archive),
        ('::/boot/limine/limine.conf', work/'installed-limine.conf'))):
        if extract_fat(esp, member, work/f'readback-{i}') != read_regular(expected, ESP_BYTES):
            raise RuntimeError(f'installed ESP readback differs: {member}')
    return esp


def build(root: Path, stock_archive: Path, target: Path, *, network_v1:bool=False, fetch_fixture:Path|None=None, fetch_on_request:bool=False) -> None:
    root = root.resolve()
    if target.exists() or target.is_symlink() or target.resolve().is_relative_to('/dev'):
        raise RuntimeError('protected bundle requires a fresh ordinary directory')
    config = root/load_profile('minimal')['boot_config']
    require_tools(['mkfs.fat', 'mmd', 'mcopy', 'strip'])
    validate_payload(root, config)
    entries = stock_entries(root, stock_archive, config)
    sectors = SYSTEM_BYTES // SECTOR
    geom = _dunitfs_geometry(sectors, 2)
    session = load_installed_system(root, (sectors-geom['data_start'])*SECTOR, pbc_v1=True,network_v1=network_v1,fetch_fixture=fetch_fixture,fetch_on_request=fetch_on_request)
    _dunitfs_payload_blocks(geom, system_nodes(session.system_files, session.system_directories))
    target.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='.dunit-protected-', dir=target.parent) as tmp:
        work = Path(tmp)
        esp = make_esp(root, config, work, session.rescue_archive)
        system_path = work/'system.img'
        fresh_image(system_path, SYSTEM_BYTES)
        format_dunitfs(system_path, 0, sectors, session.system_files, version=2,
            directories=session.system_directories, executables=session.executables)
        system = read_regular(system_path, SYSTEM_BYTES, exact=True)
        seed = make_seed(work/'seed.img', session.data_directories)
        manifest = make_manifest(image_hash(esp, ESP_BYTES), system, seed)
        additions = {SYSTEM_NAME: system, SEED_NAME: seed, MANIFEST_NAME: manifest}
        if entries.keys() & additions.keys():
            raise RuntimeError('stock Live already contains protected payload')
        augmented = work/'root-archive.bin'
        with augmented.open('xb', buffering=0) as f:
            write_all(f, pack(sorted((entries | additions).items())))
            os.fsync(f.fileno())
        if read_archive(read_regular(augmented, 65*MIB)) != (entries | additions):
            raise RuntimeError('augmented archive readback differs')
        target.mkdir(mode=0o700)
        os.link(esp, target/esp.name, follow_symlinks=False)
        os.link(augmented, target/augmented.name, follow_symlinks=False)
    print(f'[PROTECTED-INSTALLER] ready: {target}')


def make_live_iso(root: Path, bundle: Path) -> Path:
    """Pack a dedicated UEFI-only installer without a legacy BIOS payload."""
    config = root/'limine_minimal.conf'  # installer entry, never volatile Live init
    require_tools(['xorriso'])
    result = bundle/'protected-live.iso'
    if result.exists() or result.is_symlink():
        raise RuntimeError('protected ISO output already exists')
    with tempfile.TemporaryDirectory(prefix='.dunit-protected-iso-', dir=bundle) as tmp:
        work = Path(tmp)
        tree = work/'tree'
        (tree/'boot/limine').mkdir(parents=True)
        (tree/'EFI/BOOT').mkdir(parents=True)
        for src, dst in ((root/'build/kernel.elf','boot/kernel.elf'),
                         (bundle/'root-archive.bin','boot/root-archive.bin'),
                         (bundle/'installer-esp.img','boot/installer-esp.img'),
                         (root/'limine/BOOTX64.EFI','EFI/BOOT/BOOTX64.EFI'),
                         (root/'limine/limine-uefi-cd.bin','boot/limine/limine-uefi-cd.bin')):
            shutil.copyfile(src,tree/dst)
        text = config.read_text(encoding='utf-8')
        bios = '    module_path: boot():/boot/installer-bios.bin\n'
        if text.count(bios) != 1 or text.count('/Dunit Minimal - Terminal') != 1:
            raise RuntimeError('unexpected stock Minimal boot configuration')
        text = text.replace(bios,'').replace('interface_branding: Dunit Minimal','interface_branding: Dunit Protected Installer')
        text = text.replace('/Dunit Minimal - Terminal','/Dunit Protected Installer - UEFI')
        (tree/'boot/limine/limine.conf').write_text(text,encoding='utf-8')
        staged = work/'protected-live.iso'
        subprocess.run(['xorriso','-as','mkisofs','--efi-boot','boot/limine/limine-uefi-cd.bin',
            '-efi-boot-part','--efi-boot-image','--protective-msdos-label',str(tree),'-o',str(staged)],check=True)
        os.link(staged,result,follow_symlinks=False)
    return result


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--live-archive', type=Path, required=True)
    p.add_argument('--out-dir', type=Path, required=True)
    p.add_argument('--iso', action='store_true', help='also produce the dedicated UEFI live ISO')
    p.add_argument('--network-v1',action='store_true',help='opt-in single-interface installed netd profile')
    p.add_argument('--fetch-fixture', type=Path, help='isolated local HTTPS fixture only; not production trust')
    p.add_argument("--fetch-on-request", action="store_true", help="start the isolated one-shot fixture only on the private operator install request")
    a = p.parse_args()
    build(ROOT, a.live_archive, a.out_dir,network_v1=a.network_v1,fetch_fixture=a.fetch_fixture,fetch_on_request=a.fetch_on_request)
    if a.iso:
        print(make_live_iso(ROOT,a.out_dir))


if __name__ == '__main__':
    main()
