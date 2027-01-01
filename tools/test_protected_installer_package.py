#!/usr/bin/env python3
"""Check exact protected bundle wire format and optional actual built payload."""
import argparse
import hashlib
from pathlib import Path
import struct
import tempfile
import unittest
import zlib

from boot_image_validation import check_efi, extract_fat
from check_image_profile import read_archive, verify_entries
from esp_fat32 import verify_fat32_image
from install_disk import system_nodes
from installed_system import load_installed_system
from pack_protected_installer import (ROOT, MIB, ESP_BYTES, SYSTEM_BYTES, SEED_BYTES,
    SYSTEM_NAME, SEED_NAME, MANIFEST_NAME, make_manifest, make_seed, verify_seed,
    read_regular, image_hash, build)
from test_installed_system_image import read_partition

DIRS = ('/users', '/var', '/var/pbc', '/var/pbc-inbox')

class PackagingTest(unittest.TestCase):
    def test_manifest_exact_fields(self):
        system = bytes(SYSTEM_BYTES)
        seed = b'Z' * SEED_BYTES
        esp = bytes(range(32))
        raw = make_manifest(esp, system, seed)
        self.assertEqual(len(raw), 512)
        self.assertEqual(raw[:17], b'DUNITPBCINSTALL1\0')
        self.assertEqual(raw[17:24], bytes(7))
        self.assertEqual(struct.unpack_from('<QQQ', raw, 24), (150994944,33554432,262144))
        self.assertEqual(raw[48:144], esp+hashlib.sha256(system).digest()+hashlib.sha256(seed).digest())
        self.assertEqual(raw[144:], bytes(368))
        for args in ((esp[:-1],system,seed),(esp,system[:-1],seed),(esp,system,seed[:-1])):
            with self.assertRaises(RuntimeError): make_manifest(*args)

    def test_geometry_independent_directory_only_seed(self):
        with tempfile.TemporaryDirectory() as d:
            seed = make_seed(Path(d)/'seed.img', DIRS)
            self.assertEqual(len(seed),262144)
            self.assertEqual(seed,make_seed(Path(d)/'second.img',DIRS))
            rows = [seed[i:i+256] for i in range(0,len(seed),256) if seed[i]]
            self.assertEqual(len(rows),4)
            self.assertEqual([r[132:132+int.from_bytes(r[128:130],'little')].decode() for r in rows],
                ['users','var','var/pbc','var/pbc-inbox'])
            bad = bytearray(seed); bad[4] = 1
            bad[252:256] = struct.pack('<I',zlib.crc32(bad[:252]))
            with self.assertRaises(RuntimeError): verify_seed(bytes(bad),DIRS)
            bad = bytearray(seed); bad[4*256+9] = 1
            with self.assertRaises(RuntimeError): verify_seed(bytes(bad),DIRS)
            with self.assertRaises(RuntimeError): verify_seed(seed,DIRS+('/unexpected',))

    def test_refuses_existing_or_symlink_dest_without_reading_inputs(self):
        with tempfile.TemporaryDirectory() as d:
            d=Path(d); existing=d/'existing';existing.mkdir()
            marker=existing/'marker';marker.write_bytes(b'keep')
            linked=d/'link';linked.symlink_to(existing)
            for out in (existing,linked):
                with self.assertRaisesRegex(RuntimeError,'fresh ordinary directory'):
                    build(d,d/'missing',out)
            self.assertEqual(marker.read_bytes(),b'keep')


def verify_real_bundle(bundle: Path, live: Path):
    stock = read_archive(read_regular(live,32*MIB)); verify_entries(stock,'minimal')
    actual = read_archive(read_regular(bundle/'root-archive.bin',65*MIB))
    case = unittest.TestCase()
    case.assertEqual(set(actual)-set(stock),{SYSTEM_NAME,SEED_NAME,MANIFEST_NAME})
    case.assertEqual({name:actual[name] for name in stock},stock)
    system,seed,manifest = [actual[name] for name in (SYSTEM_NAME,SEED_NAME,MANIFEST_NAME)]
    esp = bundle/'installer-esp.img'
    case.assertEqual(esp.stat().st_size,144*MIB)
    case.assertEqual(len(system),32*MIB); case.assertEqual(len(seed),256*1024)
    case.assertEqual(manifest,make_manifest(image_hash(esp,ESP_BYTES),system,seed))
    case.assertEqual(system[:8],b'DUNITFS2'); case.assertEqual(system[:512],system[512:1024])
    case.assertEqual(struct.unpack_from('<Q',system,16),(65536,))
    case.assertEqual(struct.unpack_from('<III',system,40),(256,16,48))
    case.assertEqual(struct.unpack_from('<QQQ',system,64),(2,50,98))
    case.assertEqual(struct.unpack_from('<I',system,88)[0],zlib.crc32(system[1024:50*512]))
    case.assertEqual(system[50*512:98*512],bytes(48*512))
    session=load_installed_system(ROOT,(65536-98)*512,pbc_v1=True)
    verify_seed(seed,DIRS)
    case.assertEqual(session.data_directories,DIRS)
    with tempfile.TemporaryDirectory() as d:
        d=Path(d); raw=d/'system.img'; raw.write_bytes(system)
        magic,tree=read_partition(raw,1,parts={1:(0,65536)})
        case.assertEqual(magic,b'DUNITFS2')
        expected={'/'+p:(0o755 if value is None or '/'+p in session.executables else 0o644,value)
            for p,value in system_nodes(session.system_files,session.system_directories).items()}
        case.assertEqual(tree,expected)
        verify_fat32_image(esp,0,294912,1)
        efi=extract_fat(esp,'::/EFI/BOOT/BOOTX64.EFI',d/'efi'); check_efi(efi,'x86_64')
        case.assertEqual(efi,(ROOT/'limine/BOOTX64.EFI').read_bytes())
        kernel=extract_fat(esp,'::/boot/kernel.elf',d/'kernel')
        case.assertEqual(kernel,(ROOT/'build/kernel.elf').read_bytes())
        rescue=extract_fat(esp,'::/boot/initrd.img',d/'rescue')
        case.assertEqual(rescue,session.rescue_archive)
        case.assertEqual(set(read_archive(rescue)),{'/app/dsh','/assets/exec-path'})
        cfg=extract_fat(esp,'::/boot/limine/limine.conf',d/'cfg').decode()
        case.assertIn('dunit.root=session-v1',cfg); case.assertIn('dunit.root=recovery',cfg)
        case.assertNotIn('installer-esp.img',cfg); case.assertNotIn('installer-bios.bin',cfg)
    print('[PROTECTED-INSTALLER] actual FAT/System/seed/manifest and Live identity verified')

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--bundle',type=Path);p.add_argument('--live-archive',type=Path)
    a=p.parse_args()
    if (a.bundle is None)!=(a.live_archive is None): p.error('--bundle requires --live-archive')
    result=unittest.TextTestRunner(verbosity=2).run(unittest.defaultTestLoader.loadTestsFromTestCase(PackagingTest))
    if not result.wasSuccessful(): raise SystemExit(1)
    if a.bundle is not None: verify_real_bundle(a.bundle,a.live_archive)
