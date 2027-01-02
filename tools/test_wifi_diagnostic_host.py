#!/usr/bin/env python3
"""Host invariants and synthetic media checks only; not a native boot witness."""
from pathlib import Path
import hashlib
import json
import os
import tempfile
import unittest
import tomllib

import pack_wifi_diagnostic as p
import test_wifi_diagnostic_live as live

ROOT=Path(os.environ.get('DUNIT_DIAGNOSTIC_TEST_BASE',Path(__file__).resolve().parents[1]))


def stock():
    cfg=(ROOT/'assets/dwm/default.toml').read_bytes()
    metadata=(ROOT/'images/dwm/profile.json').read_bytes()
    return {p.PROFILE:metadata,p.DWM_CONFIG[0]:cfg,p.DWM_CONFIG[1]:cfg,
            **{name:b'x' for name in p.REMOVALS},'/app/dsh':b'\x7fELF wifi-report',
            '/app/gui_terminal':b'unchanged native app','/system/share/one.txt':b'unchanged asset'}


def serial_fixture(firmware):
    # Model of the oracle only. QEMU gates consume real qemu-serial.full.log.
    return '\n'.join([f'[BOOT] firmware={firmware.upper()}','[DUNIT-ROOT] live-volatile persist=volatile; no disk mount',
        '[GUI] launching /app/init',live.DESKTOP_READY,'[GUI-PRESENT] app=gui_terminal',live.PRESENT,live.PROMPT,
        '[STDOUT] '+live.HEADER,'PCI cache: total=5 stored=5 truncated=no',live.COUNT,live.ABSENT,live.REGISTERED,live.NO_NIC,
        '[STDOUT] '+live.USAGE,'[STDOUT] '+live.RAW_DENY,'[STDOUT] '+live.SETUP_DENY,'[STDOUT] '+live.FOOTER,''])


class DiagnosticTests(unittest.TestCase):
    def test_exact_transform(self):
        original=stock(); additions={'/system/firmware/test.bin':b'firmware'}
        output=p.transform(original,additions)
        self.assertEqual(original.keys()-output.keys(),p.REMOVALS)
        self.assertEqual(output.keys()-original.keys(),additions.keys())
        changed={k for k in output.keys()&original.keys() if output[k]!=original[k]}
        self.assertEqual(changed,set(p.DWM_CONFIG)|{p.PROFILE})
        self.assertEqual(p.read_archive(p.archive(output)),output)
        metadata=json.loads(output[p.PROFILE]);self.assertEqual(metadata['installer_esp_mib'],0)
        self.assertNotIn('gui_welcome',tomllib.loads(output[p.DWM_CONFIG[0]].decode())['application'])
        self.assertEqual(output[p.DWM_CONFIG[0]],output[p.DWM_CONFIG[1]])

    def test_refuse_collision_and_missing_alias(self):
        for path in ('/app/gui_terminal','/app/setup'):
            with self.assertRaises(ValueError):p.transform(stock(),{path:b'collision'})
        a=stock();a[p.DWM_CONFIG[0]]+=b'\n'
        with self.assertRaises(ValueError): p.transform(a,{})
        a=stock();del a['/app/setup']
        with self.assertRaises(ValueError):p.transform(a,{})

    def test_refuse_retained_install_launch_references(self):
        a=stock();a['/system/services/extra.toml']=b'exec = "/app/setup"\n'
        with self.assertRaises(ValueError): p.transform(a,{})
        a=stock();b=a[p.DWM_CONFIG[0]].replace(b'entries = []',b'entries = ["gui_welcome"]')
        for alias in p.DWM_CONFIG:a[alias]=b
        with self.assertRaises(ValueError): p.transform(a,{})
        a=stock();b=a[p.DWM_CONFIG[0]].replace(b'terminal = "/app/gui_terminal"',b'terminal = "/app/other"')
        for alias in p.DWM_CONFIG:a[alias]=b
        with self.assertRaises(ValueError):p.transform(a,{})

    def test_config_and_report_refusals(self):
        p.verify_config(p.BOOT_CONFIG)
        for extra in (b'/alternate\n',b'    module_path: boot():/boot/installer-esp.img\n',b'    cmdline: wifi_probe=1\n'):
            with self.assertRaises(ValueError):p.verify_config(p.BOOT_CONFIG+extra)
        with self.assertRaises(ValueError):p.verify_config(p.BOOT_CONFIG.replace(b'live-volatile',b'default'))
        p.verify_report(b'\x7fELF wifi-report',b'\x7fELF wifi-report')
        with self.assertRaises(ValueError):p.verify_report(b'\x7fELF old kernel',b'\x7fELF wifi-report')

    def test_pinned_input_copy(self):
        with tempfile.TemporaryDirectory() as d:
            root=Path(d);src=root/'source';src.write_bytes(b'current'); dst=root/'verified'
            p.copy_stock(src,dst,p.sha(b'current'));self.assertEqual(dst.read_bytes(),b'current')
            with self.assertRaises(FileExistsError):p.copy_stock(src,dst,p.sha(b'current'))
            with self.assertRaises(ValueError):p.copy_stock(src,root/'bad',p.sha(b'other'))
            (root/'link').symlink_to(src)
            with self.assertRaises(OSError):p.copy_stock(root/'link',root/'refused',p.sha(b'current'))

    def test_actual_serial_oracle_negative_controls(self):
        for firmware in ('bios','uefi'):
            s=serial_fixture(firmware);r=live.verify_serial(s,firmware);self.assertEqual(r['wireless_cached'],0)
            for broken in (s.replace('[STDOUT] '+live.HEADER,live.HEADER),s.replace('stored=5','stored=4'),
                           s.replace('[STDOUT] '+live.RAW_DENY,'[STDOUT] raw accepted'),s.replace('[STDOUT] '+live.SETUP_DENY,'setup started'),
                           s.replace('[STDOUT] '+live.FOOTER,'echo '+live.FOOTER),s+'[WELCOME] unexpected\n',s+'[DUNITFS] auto-mounted\n',s+'[WIFI] Gen2 probe: no matching PCI adapter\n',s+'[WIFI] Gen2 passive scan: no matching PCI adapter\n'):
                with self.assertRaises(ValueError):live.verify_serial(broken,firmware)

    def test_pristine_bios_loader_and_post_pack_table(self):
        limine=Path(os.environ['DUNIT_DIAGNOSTIC_TEST_LIMINE']); loaders=p.checked_bootloaders(limine)
        bios=loaders['limine-bios-cd.bin']
        # The upstream Git blob is pristine; an ISO-extracted copy has an
        # xorriso boot-info-table, and must never be accepted as source input.
        self.assertEqual(p.sha(bios),'6eee0485702a0dc8a2df6f5e00bc6494a2a4a9d97f1dff2bdeed96e6e9f937d2')
        changed=bytearray(bios);changed[9]^=1;changed[21]^=1
        self.assertEqual(p.normalized_bios_cd(bios),p.normalized_bios_cd(bytes(changed)))
        with tempfile.TemporaryDirectory() as d:
            root=Path(d)
            for name,data in loaders.items():(root/name).write_bytes(data)
            (root/'limine-bios-cd.bin').write_bytes(changed)
            with self.assertRaises(ValueError):p.checked_bootloaders(root)
        changed[64]^=1
        self.assertNotEqual(p.normalized_bios_cd(bios),p.normalized_bios_cd(bytes(changed)))

    def test_actual_deterministic_synthetic_boot_media(self):
        # Host-only proof that exact pinned loaders and packaging are stable.
        limine=Path(os.environ['DUNIT_DIAGNOSTIC_TEST_LIMINE']); loaders=p.checked_bootloaders(limine)
        entries=p.transform(stock(),{'/system/firmware/test.bin':b'firmware'})
        k=b'\x7fELF wifi-report synthetic host fixture';arch=p.archive(entries); digests=[]
        with tempfile.TemporaryDirectory() as d:
            root=Path(d)
            for n in ('one','two'):
                w=root/n;w.mkdir();tree=w/'tree';tree.mkdir();host=w/'host';host.mkdir()
                files={'boot/kernel.elf':k,'boot/root-archive.bin':arch,'boot/limine/limine.conf':p.BOOT_CONFIG,'EFI/BOOT/BOOTX64.EFI':loaders['BOOTX64.EFI']}
                for name in ('limine-bios.sys','limine-bios-cd.bin','limine-uefi-cd.bin'):files['boot/limine/'+name]=loaders[name]
                for name,data in files.items():path=tree/name;path.parent.mkdir(parents=True,exist_ok=True);path.write_bytes(data)
                for name in ('limine.c','limine-bios-hdd.h'):(host/name).write_bytes(loaders[name])
                image=w/'synthetic.iso';p.pack_media(tree,image,host,1798761600);p.verify_output(image,w/'verified',loaders,k,arch)
                digests.append(p.file_digest(image,p.MAX_ISO))
            self.assertEqual(*digests)
            print('SYNTHETIC HOST MEDIA (never release/native proof):',digests[0])


if __name__=='__main__':unittest.main(verbosity=2)
