#!/usr/bin/env python3
"""Qualify the exact diagnostic ISO via the normal graphical Terminal on BIOS and UEFI.

No disks, no NIC, no external peer, no installation and no scan. Never substitutes
an older stock ISO or synthetic terminal/wifi success for a fresh release proof.
"""
from __future__ import annotations
import argparse
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib

from pack_wifi_diagnostic import (MAX_ISO, MAX_ARCHIVE, ISO_NAME, MANIFEST, MANIFEST_SHA,
    LIMINE_COMMIT, BOOT_FILES, PROFILE, DWM_CONFIG, REMOVALS, bounded_read, file_digest,
    sha, require, verify_config, verify_no_welcome, verify_report, extract_image, read_archive)
from wifi_diagnostic_firmware.verify_diagnostic_stage import load_manifest
from boot_image_validation import verify_efi_media
from test_dwm_release_network import PRESENT, PROMPT, DESKTOP_READY

ROOT=Path(__file__).resolve().parents[1]
HEADER='wifi-report: inventory only (no Wi-Fi scan or association)'
COUNT='Wireless class 02:80 type 0: cached=0 verified=0 unavailable=0'
ABSENT='No wireless function in the complete cached PCI inventory.'
REGISTERED='Registered network drivers (separate inventory, not association): count=0'
NO_NIC='No registered network drivers.'
USAGE='Usage: wifi-report'
RAW_DENY='dsh: blkread diagnostic 0: diagnostic unavailable (err -1)'
SETUP_DENY='dsh: command not found: setup'
FOOTER='WIFI-DIAGNOSTIC-TERMINAL-OK'
FORBIDDEN=('[PANIC]','[USER-FAULT]','gui_server: FAIL','gui_server: shell rejected','gui_server: boot shell rejected',
           'gui_terminal: FAIL','CRITICAL','application failed:', '[WELCOME]', '[WELCOME-INSTALLER]',
           '[DUNITFS] auto-mounted','[BOOT-GPT] candidate','[NET] pci nic ','[NET] packet queue driver=',
           '[NETD] nic0 DHCPv4 enabled','[NETD] DHCP bound ','[NETD] dual-stack v2 socket bridge ready',
           '[WIFI] Gen2 probe','[WIFI] Gen2 passive scan','[WIFI] Gen2 ALIVE','[WIFI] Gen2 NVM','[WIFI] Gen2 BSS')


def verify_serial(serial, firmware):
    start=serial.find(PRESENT)
    prompt=serial.find(PROMPT,start+len(PRESENT)) if start>=0 else -1
    end=re.search(rf'(?m)^\[STDOUT\] {FOOTER}\r?$',serial)
    require(start>=0 and prompt>start and end is not None and end.start()>prompt,'no normal graphical DSH prompt and footer')
    require(all(marker in serial[:prompt] for marker in (f'[BOOT] firmware={firmware.upper()}',
        '[DUNIT-ROOT] live-volatile persist=volatile; no disk mount','[GUI] launching /app/init',DESKTOP_READY,
        '[GUI-PRESENT] app=gui_terminal')), 'actual expected Live/desktop/terminal boot markers absent')
    require(not any(marker in serial for marker in FORBIDDEN),'forbidden installer/network/failure marker')
    scene=serial[prompt:end.start()]
    # The report's first line must be actual stdout, not a keyboard echo.
    pattern=(r'(?m)^\[STDOUT\] '+re.escape(HEADER)+r'\r?\n'
             r'PCI cache: total=([1-9]\d*) stored=([1-9]\d*) truncated=no\r?\n'
             +re.escape(COUNT)+r'\r?\n'+re.escape(ABSENT)+r'\r?\n'+re.escape(REGISTERED)+r'\r?\n'+re.escape(NO_NIC)+r'\r?$')
    matches=list(re.finditer(pattern,scene));require(len(matches)==1,'exact complete diskless Wi-Fi inventory not relayed by DSH')
    report=matches[0]; require(report[1]==report[2],'cache count unexpectedly incomplete')
    after=report.end()
    for marker in (USAGE,RAW_DENY,SETUP_DENY):
        results=list(re.finditer(r'(?m)^\[STDOUT\] '+re.escape(marker)+r'\r?$',scene))
        require(len(results)==1 and results[0].start()>after,'missing ordered exact DSH refusal: '+marker)
        after=results[0].end()
    return {'pci_cache_total':int(report[1]),'wireless_cached':0,'registered_network_drivers':0,'installer_denied':True,'raw_disk_denied':True,'arguments_refused':True}


def verify_image(iso, receipt, commit, run, scratch):
    require(receipt['schema']=='dunit-wifi-diagnostic-image-v1' and receipt['iso']==ISO_NAME and iso.name==ISO_NAME,
            'wrong release image identity')
    require(receipt['source_commit']==commit and receipt['source_run']==run and receipt['firmware_manifest_sha256']==MANIFEST_SHA,
            'image receipt does not identify this current-source run')
    require(receipt['installer'] is False and receipt['root']=='live-volatile' and receipt['managed_wifi'] is False,
            'unsupported installation or managed Wi-Fi scope')
    require(receipt['limine_commit']==LIMINE_COMMIT and receipt['firmware_files']==75 and receipt['firmware_bytes']==83301238,
            'unexpected reviewed firmware coverage')
    require(file_digest(iso,MAX_ISO)==(receipt['bytes'],receipt['sha256']),'exact image receipt digest/size mismatch')
    files=scratch/'iso';extract_image(iso,files,whole=True)
    verify_config((files/'boot/limine/limine.conf').read_bytes())
    k=bounded_read(files/'boot/kernel.elf',64*1024**2); raw=bounded_read(files/'boot/root-archive.bin',MAX_ARCHIVE)
    entries=read_archive(raw); verify_no_welcome(entries);verify_report(k,entries['/app/dsh'])
    require(sha(k)==receipt['kernel_sha256'] and sha(entries['/app/dsh'])==receipt['dsh_sha256'] and sha(raw)==receipt['diagnostic_initrd_sha256'],'native kernel/DSH/initrd digest mismatch')
    expected=load_manifest(MANIFEST)
    require({k for k in entries if k.startswith('/system/firmware/')}=={e['destination'] for e in expected['entries'] if e['kind']=='firmware'}, 'unexpected firmware inventory')
    for entry in expected['entries']:
        data=entries[entry['destination']];require(len(data)==entry['bytes'] and sha(data)==entry['sha256'],'embedded pinned firmware/license mismatch: '+entry['destination'])
    metadata=json.loads(entries[PROFILE]); require(metadata['name']=='dwm-wifi-diagnostic-v1' and metadata['installer_esp_mib']==0 and metadata['boot_config']=='limine_wifi_diagnostic.conf','diagnostic archive metadata mismatch')
    efi_dir=scratch/'efi';efi_dir.mkdir();verify_efi_media(iso,efi_dir,('x86_64',))
    config=tomllib.loads(entries[DWM_CONFIG[1]].decode());return config['launcher']['entries'].index('gui_terminal')


def boot(iso, directory, firmware, terminal_index):
    directory.mkdir()
    def key(*codes): return [{'execute':'send-key','arguments':{'keys':[{'type':'qcode','data':c} for c in codes],'hold-time':80}},{'delay_ms':180}]
    actions=key('meta_l','spc')
    for _ in range(terminal_index):actions+=key('down')
    actions+=key('ret')+[{'wait_marker':PRESENT,'timeout':90},{'wait_marker':PROMPT,'timeout':90}]
    for cmd,marker in [('wifi-report',NO_NIC),('wifi-report scan',USAGE),('blkread diagnostic 0',RAW_DENY),('setup',SETUP_DENY),('echo '+FOOTER,'[STDOUT] '+FOOTER)]:
        actions.extend([{'type_text':cmd,'key_interval_ms':90},{'wait_marker':marker,'timeout':45},{'delay_ms':600}])
    markers={'description':'Diagnostic ISO actual graphical Terminal, diskless and no NIC ('+firmware+')',
             'required':[f'[BOOT] firmware={firmware.upper()}','[DUNIT-ROOT] live-volatile persist=volatile; no disk mount','[GUI] launching /app/init',DESKTOP_READY,'[GUI-PRESENT] app=gui_terminal',PRESENT,PROMPT,HEADER,COUNT,ABSENT,REGISTERED,NO_NIC,USAGE,RAW_DENY,SETUP_DENY,'[STDOUT] '+FOOTER],
             'forbidden':list(FORBIDDEN),'run':{'actions':actions}}
    m=directory/'markers.json';m.write_text(json.dumps(markers,indent=2)+'\n')
    args=[sys.executable,str(ROOT/'tools/qemu_test.py'),'--iso',str(iso),'--accel','tcg','--cpus','2','--mem','1536M',
          '--qmp-transport','stdio','--qemu-arg=-nic','--qemu-arg=none','--ready-marker',DESKTOP_READY,
          '--boot-timeout','180','--timeout','360','--post-boot-delay','3','--markers-file',str(m),
          '--workdir',str(directory),'--json']
    if firmware=='uefi':args.append('--uefi')
    with (directory/'qemu-result.json').open('w') as out,(directory/'qemu-stderr.log').open('w') as err:
        subprocess.run(args,cwd=ROOT,stdout=out,stderr=err,check=True,timeout=390)
    result=json.loads((directory/'qemu-result.json').read_text());require(result['ok'] is True and result['booted'] is True and result['exit_code']==0 and result['commands']==[] and not result['missing_markers'] and not result['forbidden_hits'],'native QEMU result failure')
    require(not (directory/'net-peer.json').exists(),'unexpected network peer')
    serial=directory/'qemu-serial.full.log'; evidence=verify_serial(serial.read_text(errors='strict'),firmware)
    return {'firmware':firmware,'status':'PASS','diskless':True,'nic':'none','accel':'tcg','serial_sha256':file_digest(serial,16*1024**2)[1],**evidence}


def main():
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--iso',type=Path,required=True);p.add_argument('--receipt',type=Path,required=True);p.add_argument('--source-commit',required=True);p.add_argument('--source-run',required=True);p.add_argument('--workdir',type=Path,required=True);a=p.parse_args()
    iso=a.iso.resolve();work=a.workdir.resolve();require(not work.exists() and not any(work.is_relative_to(x) for x in ('/dev','/proc','/sys')),'fresh regular private workdir required');work.mkdir()
    receipt=json.loads(bounded_read(a.receipt,64*1024));expected=(receipt['bytes'],receipt['sha256'])
    with tempfile.TemporaryDirectory(dir=work) as tmp: terminal_index=verify_image(iso,receipt,a.source_commit,a.source_run,Path(tmp))
    cases=[]
    for mode in ('bios','uefi'):
        require(file_digest(iso,MAX_ISO)==expected,'input changed before boot')
        cases.append(boot(iso,work/mode,mode,terminal_index))
        require(file_digest(iso,MAX_ISO)==expected,'read-only ISO changed during boot')
    result={'schema':'dunit-wifi-diagnostic-live-v1','iso':ISO_NAME,'bytes':expected[0],'sha256':expected[1],
            'source_commit':a.source_commit,'source_run':a.source_run,'installer':False,'managed_wifi':False,'cases':cases}
    target=work/'wifi-diagnostic-live-receipt.json'
    with target.open('x') as out:out.write(json.dumps(result,sort_keys=True,indent=2)+'\n')
    print(json.dumps(result,sort_keys=True));return 0

if __name__=='__main__':raise SystemExit(main())
