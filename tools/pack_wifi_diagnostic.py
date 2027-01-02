#!/usr/bin/env python3
"""Derive a separate, non-installable, volatile DWM Wi-Fi inventory ISO.

Input must be the current checkout's freshly built stock x86_64 DWM release.
Never modify it; preserve every byte except explicitly removed installer launch
paths, two Welcome configuration aliases and diagnostic metadata. Firmware is
pinned, licensed file data, never a new service, probe or authority.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import struct
import subprocess
import tempfile
import datetime
import tomllib
import uuid

from check_image_profile import check_iso, read_archive
from boot_image_validation import verify_efi_media
from build_rolling_system_payload import _without_welcome
from wifi_diagnostic_firmware.verify_diagnostic_stage import load_manifest, verify_stage

ISO_NAME = 'dunit_dwm_wifi_diagnostic.iso'
MANIFEST = Path(__file__).parent / 'wifi_diagnostic_firmware/diagnostic-firmware-public.json'
MANIFEST_SHA = 'a1f7e03d24fed91ee2978b7f6c0300e970bfa32999f221648a99323d9bdde663'
MAX_ISO = 768 * 1024**2
MAX_ARCHIVE = 256 * 1024**2
LIMINE_COMMIT = 'aad3edd370955449717a334f0289dee10e2c5f01'
LIMINE_HASHES = {
    'BOOTX64.EFI':'51ca2b20ed14bbc678a396cdfb0c1d941acbc155cabebc9bfafabe4cdae1be73',
    'limine-bios.sys':'b94bd7ae8a7faf58c7c9ba727b7becfe2f5161b2c5b60096e98853aa263f5150',
    # Pristine pinned Git blob, not an ISO-extracted copy with boot-info-table data.
    'limine-bios-cd.bin':'6eee0485702a0dc8a2df6f5e00bc6494a2a4a9d97f1dff2bdeed96e6e9f937d2',
    'limine-uefi-cd.bin':'0ea0aa408c464014a306840acc843dc564e54f602b2077852ceb34178488bd03',
    'limine.c':'bf95953c35a342d9c5b83a88a8c18933a662b6af5c00a3edc131daefe748dc47',
    'limine-bios-hdd.h':'2b58563f9f274b5abc49637f3e70d798fbe4dd03ec5974fa2733a33e320ca2b0',
}
REMOVALS = {'/app/setup', '/system/libexec/gui_welcome', '/system/boot-services/live-welcome.policy'}
DWM_CONFIG = ('/assets/dwm/default.toml', '/system/share/dwm/default.toml')
PROFILE = '/system/share/dunit-image.json'
BOOT_CONFIG = b'''timeout: 0\n\n/Dunit Wi-Fi diagnostic (Live only - no installer)\n    protocol: limine\n    kernel_path: boot():/boot/kernel.elf\n    module_path: boot():/boot/root-archive.bin\n    cmdline: mode=gui dunit.root=live-volatile\n    resolution: 1920x1080x32\n    kaslr: no\n'''
BOOT_FILES = {'boot/kernel.elf','boot/root-archive.bin','boot/limine/limine-bios.sys','boot/limine/limine-bios-cd.bin','boot/limine/limine-uefi-cd.bin','boot/limine/limine.conf','EFI/BOOT/BOOTX64.EFI'}
HEX = re.compile(r'[0-9a-f]{64}\Z')


def require(condition, reason):
    if not condition: raise ValueError(reason)


def sha(data): return hashlib.sha256(data).hexdigest()


def bounded_read(path: Path, limit: int, expected=None):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    try:
        start = os.fstat(fd)
        require(stat.S_ISREG(start.st_mode) and 0 < start.st_size <= limit, f'not bounded regular file: {path}')
        data = bytearray()
        while len(data) < start.st_size:
            part = os.read(fd, min(1024**2, start.st_size-len(data)))
            require(part, f'short input: {path}')
            data.extend(part)
        require(not os.read(fd, 1), f'input grew: {path}')
        end = os.fstat(fd)
        require((start.st_dev,start.st_ino,start.st_size,start.st_mtime_ns,start.st_ctime_ns) == (end.st_dev,end.st_ino,end.st_size,end.st_mtime_ns,end.st_ctime_ns), f'input changed: {path}')
        if expected is not None: require(sha(data) == expected, f'digest mismatch: {path}')
        return bytes(data)
    finally: os.close(fd)


def file_digest(path, limit, destination=None):
    fd=os.open(path,os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK)
    out=None
    try:
        start=os.fstat(fd); require(stat.S_ISREG(start.st_mode) and 0<start.st_size<=limit,'invalid bounded file')
        if destination is not None: out=destination.open('xb')
        digest=hashlib.sha256(); count=0
        while count<start.st_size:
            part=os.read(fd,min(1024**2,start.st_size-count)); require(part,'short input')
            count+=len(part); digest.update(part)
            if out is not None: out.write(part)
        require(not os.read(fd,1),'input grew')
        end=os.fstat(fd)
        require((start.st_dev,start.st_ino,start.st_size,start.st_mtime_ns,start.st_ctime_ns)==(end.st_dev,end.st_ino,end.st_size,end.st_mtime_ns,end.st_ctime_ns),'input changed')
        if out is not None: out.flush(); os.fsync(out.fileno())
        return count,digest.hexdigest()
    finally:
        os.close(fd)
        if out is not None: out.close()


def copy_stock(source,destination,expected):
    count,digest=file_digest(source,MAX_ISO,destination)
    require(digest==expected,'stock SHA256 mismatch')
    require(file_digest(destination,MAX_ISO)==(count,digest),'stock copy readback mismatch')


def run(*argv, capture=False):
    return subprocess.run([str(x) for x in argv], check=True, stdout=subprocess.PIPE if capture else None, stderr=subprocess.STDOUT if capture else None).stdout


def checked_bootloaders(limine: Path):
    return {name: bounded_read(limine / name, 32 * 1024**2, digest) for name,digest in LIMINE_HASHES.items()}


def extract_image(iso: Path, output: Path, *, whole=False):
    output.mkdir()
    run('xorriso','-osirrox','on','-indev',iso,'-extract','/',output, capture=True)
    files = set()
    for path in output.rglob('*'):
        require(not path.is_symlink() and (path.is_dir() or path.is_file()), f'unexpected extracted object: {path}')
        if path.is_file(): files.add(path.relative_to(output).as_posix())
    if whole: require(files == BOOT_FILES | {'boot.catalog'}, f'unexpected diagnostic ISO inventory: {sorted(files ^ (BOOT_FILES | {"boot.catalog"}))}')
    return files


def normalized_bios_cd(data):
    require(len(data)>=64, 'short BIOS CD loader')
    return data[:8] + bytes(56) + data[64:]


def check_loaders(tree, loaders):
    for name in ('limine-bios.sys','limine-bios-cd.bin','limine-uefi-cd.bin','BOOTX64.EFI'):
        path = tree/('EFI/BOOT/BOOTX64.EFI' if name.endswith('.EFI') else 'boot/limine/'+name)
        data = bounded_read(path, 32*1024**2)
        if name == 'limine-bios-cd.bin':
            require(normalized_bios_cd(data)==normalized_bios_cd(loaders[name]), 'BIOS CD differs outside boot-info table')
        else: require(data==loaders[name], f'boot loader mismatch: {name}')


def verify_config(data):
    require(data == BOOT_CONFIG, 'diagnostic boot configuration not exact single volatile GUI entry')


def strip_welcome(data):
    return _without_welcome(data)


def verify_no_welcome(entries):
    require(not set(entries)&REMOVALS, 'installer executable/permission retained')
    for name,data in entries.items():
        if name.endswith(('.toml','.policy')) and (name.startswith('/assets/dwm/') or name.startswith('/system/share/dwm/') or name.startswith('/system/services/') or name.startswith('/system/boot-services/')):
            require(not re.search(rb'gui_welcome|live-welcome|/app/setup|\[application\.setup\]|installer_esp',data,re.I), f'installer launch reference retained: {name}')
    for alias in DWM_CONFIG:
        parsed = tomllib.loads(entries[alias].decode())
        require(parsed['launcher']['terminal']=='/app/gui_terminal' and parsed['launcher']['entries'].count('gui_terminal')==1 and parsed['shortcuts']['cmd_mod']=='super' and parsed['shortcuts']['launcher'] is True, 'ordinary Terminal launch entry missing')


def verify_report(kernel, dsh):
    for name,data in [('kernel',kernel),('dsh',dsh)]:
        require(data.startswith(b'\x7fELF') and b'wifi-report' in data, f'fresh {name} has no wifi-report command')


def diagnostic_profile(data):
    value=json.loads(data)
    require(value['name']=='dwm' and value['desktop'] is True, 'not stock DWM profile')
    value['name']='dwm-wifi-diagnostic-v1'; value['boot_config']='limine_wifi_diagnostic.conf'; value['installer_esp_mib']=0
    for key,item in [('apps','setup'),('libexec','gui_welcome'),('boot_services','live-welcome.policy')]:
        require(isinstance(value[key],list) and value[key].count(item)==1, f'stock profile exact omission unavailable: {key}')
        value[key].remove(item)
    return (json.dumps(value,sort_keys=True)+'\n').encode()


def transform(entries, firmware):
    require(entries[DWM_CONFIG[0]] == entries[DWM_CONFIG[1]], 'stock DWM config aliases differ')
    require(REMOVALS <= entries.keys(), 'stock installer launch components missing')
    require(not any(name.startswith('/system/firmware/') for name in entries), 'unexpected preexisting firmware in stock image')
    require(not set(entries)&set(firmware), 'firmware overlay collision')
    result={k:v for k,v in entries.items() if k not in REMOVALS}
    for alias in DWM_CONFIG: result[alias]=strip_welcome(result[alias])
    result[PROFILE]=diagnostic_profile(result[PROFILE]); result.update(firmware)
    verify_no_welcome(result)
    return result


def archive(entries):
    total=12+sum(8+len(k.encode('utf-8'))+len(v) for k,v in entries.items())
    require(0 < total <= MAX_ARCHIVE, 'diagnostic initrd exceeds explicit bound')
    data=bytearray(b'DUNITRD1'+struct.pack('<I',len(entries)))
    for name,payload in sorted(entries.items()):
        path=name.encode('utf-8'); data.extend(struct.pack('<II',len(path),len(payload))); data.extend(path); data.extend(payload)
    result=bytes(data)
    require(read_archive(result)==entries,'diagnostic archive independent roundtrip mismatch')
    return result


def read_firmware(stage):
    raw=bounded_read(MANIFEST,1024**2,MANIFEST_SHA)
    manifest=json.loads(raw)
    # The independent exact-stage checker rejects unexpected files and license gaps.
    verify_stage(stage, load_manifest(MANIFEST))
    result={}
    for entry in manifest['entries']:
        destination=entry['destination']; size=entry['bytes']; digest=entry['sha256']
        require(destination.startswith(('/system/firmware/','/system/share/licenses/')) and destination not in result, 'invalid fixed overlay destination')
        path=stage/entry['staging_relative']; data=bounded_read(path,size,digest)
        require(len(data)==size,'firmware exact length mismatch'); result[destination]=data
    require(len(result)==75 and sum(map(len,result.values()))==83301238,'firmware overlay count/size mismatch')
    return result


def pack_media(root, target, tools, epoch):
    for path in sorted(root.rglob('*'), reverse=True):
        path.chmod(0o755 if path.is_dir() else 0o644); os.utime(path,(epoch,epoch))
    root.chmod(0o755); os.utime(root,(epoch,epoch))
    date=datetime.datetime.fromtimestamp(epoch,datetime.timezone.utc).strftime('%Y%m%d%H%M%S00')
    identity=hashlib.sha256()
    for path in (root/'boot/root-archive.bin',root/'boot/kernel.elf'):
        with path.open('rb') as f:
            for block in iter(lambda:f.read(1024**2),b''):identity.update(block)
    identity.update(BOOT_CONFIG)
    guid=str(uuid.UUID(bytes=identity.digest()[:16],version=5))
    run('xorriso','-as','mkisofs','-R','-r','-b','boot/limine/limine-bios-cd.bin','-no-emul-boot','-boot-load-size','4','-boot-info-table','--efi-boot','boot/limine/limine-uefi-cd.bin','-efi-boot-part','--efi-boot-image','--protective-msdos-label','--modification-date='+date,'--set_all_file_dates',date,'--gpt_disk_guid',guid,'-V','DUNIT_WIFI_DIAG','-o',target,root)
    run('gcc','-O2','-o',tools/'limine',tools/'limine.c')
    run(tools/'limine','bios-install',target)


def verify_output(iso, tree, loaders, expected_kernel, expected_archive):
    extract_image(iso,tree,whole=True); check_loaders(tree,loaders)
    verify_config((tree/'boot/limine/limine.conf').read_bytes())
    require((tree/'boot/kernel.elf').read_bytes()==expected_kernel,'kernel changed during repack')
    require((tree/'boot/root-archive.bin').read_bytes()==expected_archive,'diagnostic archive changed during repack')
    efi_dir=tree.parent/'verify-efi'; efi_dir.mkdir()
    require(verify_efi_media(iso,efi_dir,('x86_64',))['x86_64']==loaders['BOOTX64.EFI'],'actual El Torito loader mismatch')
    listing=run('xorriso','-indev',iso,'-report_el_torito','plain',capture=True).decode('utf-8',errors='strict')
    require(re.search(r'El Torito boot img\s*:\s*\d+\s+BIOS\s+y',listing) and re.search(r'El Torito boot img\s*:\s*\d+\s+UEFI\s+y',listing),'both boot firmware entries required')


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--stock',type=Path,required=True); p.add_argument('--stock-sha256',required=True); p.add_argument('--source-commit',required=True); p.add_argument('--source-run',required=True); p.add_argument('--epoch',type=int,required=True); p.add_argument('--limine',type=Path,required=True); p.add_argument('--firmware-stage',type=Path,required=True); p.add_argument('--output-dir',type=Path,required=True)
    a=p.parse_args(); require(HEX.fullmatch(a.stock_sha256) and re.fullmatch(r'[0-9a-f]{40}',a.source_commit) and re.fullmatch(r'[0-9]+',a.source_run),'invalid source pins')
    require(946684800<=a.epoch<=2208988800,'invalid explicit build epoch')
    require(not a.output_dir.exists() and not a.output_dir.resolve().is_relative_to('/dev') and not a.output_dir.resolve().is_relative_to('/proc') and not a.output_dir.resolve().is_relative_to('/sys'),'fresh regular private output directory required')
    a.output_dir.mkdir()
    with tempfile.TemporaryDirectory(prefix='wifi-diag-',dir=a.output_dir) as work:
        w=Path(work); stock=w/'stock.iso'; copy_stock(a.stock,stock,a.stock_sha256)
        check_iso(stock,'dwm',pbc_github_source_fetch_v1=True)
        extracted=w/'stock'; extract_image(stock,extracted)
        loaders=checked_bootloaders(a.limine); check_loaders(extracted,loaders)
        kernel=bounded_read(extracted/'boot/kernel.elf',64*1024**2); original=bounded_read(extracted/'boot/root-archive.bin',MAX_ARCHIVE)
        entries=read_archive(original); verify_report(kernel,entries['/app/dsh'])
        firmware=read_firmware(a.firmware_stage); transformed=transform(entries,firmware); updated=archive(transformed)
        root=w/'image'; hosttools=w/'hosttools'; root.mkdir(); hosttools.mkdir()
        files={'boot/kernel.elf':kernel,'boot/root-archive.bin':updated,'boot/limine/limine.conf':BOOT_CONFIG,'EFI/BOOT/BOOTX64.EFI':loaders['BOOTX64.EFI']}
        for name in ('limine-bios.sys','limine-bios-cd.bin','limine-uefi-cd.bin'): files['boot/limine/'+name]=loaders[name]
        for name,data in files.items(): path=root/name; path.parent.mkdir(parents=True,exist_ok=True); path.write_bytes(data)
        for name in ('limine.c','limine-bios-hdd.h'): (hosttools/name).write_bytes(loaders[name])
        iso=w/ISO_NAME; pack_media(root,iso,hosttools,a.epoch); verify_output(iso,w/'verify',loaders,kernel,updated)
        iso_size,iso_sha=file_digest(iso,MAX_ISO)
        receipt={'schema':'dunit-wifi-diagnostic-image-v1','iso':ISO_NAME,'bytes':iso_size,'sha256':iso_sha,'source_commit':a.source_commit,'source_run':a.source_run,'source_epoch':a.epoch,'stock_sha256':a.stock_sha256,'stock_initrd_sha256':sha(original),'kernel_sha256':sha(kernel),'dsh_sha256':sha(entries['/app/dsh']),'diagnostic_initrd_sha256':sha(updated),'firmware_manifest_sha256':MANIFEST_SHA,'firmware_files':len(firmware),'firmware_bytes':sum(map(len,firmware.values())),'installer':False,'root':'live-volatile','managed_wifi':False,'limine_commit':LIMINE_COMMIT}
        r=w/'wifi-diagnostic-image-receipt.json';r.write_text(json.dumps(receipt,sort_keys=True,indent=2)+'\n')
        os.link(iso,a.output_dir/ISO_NAME); os.link(r,a.output_dir/r.name)
        print(json.dumps(receipt,sort_keys=True))
    return 0

if __name__=='__main__': raise SystemExit(main())
