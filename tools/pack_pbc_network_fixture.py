#!/usr/bin/env python3
"""Disposable developer-only network Live image; never a release or installer.

Uses the stock GUI boot supervisor with no attached disks. The test CA and
fixed local DNS endpoint are not suitable for physical hardware/public Internet.
"""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from check_image_profile import read_archive, verify_entries
from installed_system import _read_managed_pbc, _read_program
from pack_initrd import pack
from pack_protected_installer import read_regular
from pbc_network_fixture import POLICY

ROOT=Path(__file__).resolve().parents[1]

def build(stock,fixture,out,negative=False,volatile=False,desktop_archive=None,kernel=None):
    if out.exists() or out.is_symlink() or out.resolve().is_relative_to('/dev'):
        raise RuntimeError('fresh regular fixture ISO required')
    entries=read_archive(read_regular(stock,32*1024*1024));verify_entries(entries,'minimal')
    # The fixture supplies independent exact boot executables and policies.
    for path in ("/app/pbc", "/app/init", "/system/libexec/netd",
                 "/system/boot-services/netd.toml", "/system/share/network/defaults.toml"):
        del entries[path]
    if desktop_archive is not None:
        if not volatile:raise RuntimeError('desktop network fixture requires volatile mode')
        raw=read_regular(desktop_archive,64*1024*1024)
        if hashlib.sha256(raw).hexdigest()!='f4a470bd818239c63962a879a0e3bcceef9b3062337e0bd489a5570094e949cc':
            raise RuntimeError('unexpected compact desktop fixture')
        entries=read_archive(raw)
        del entries['/app/init']
        entries['/app/gui_server']=_read_program(ROOT,'build/userspace/gui_server',8*1024*1024)
        entries['/system/libexec/gui_welcome']=_read_program(ROOT,'build/userspace/gui_welcome',8*1024*1024)
    policy=read_regular(fixture/'pbc-fetch.v1',1024)
    if policy!=POLICY:raise RuntimeError('not the isolated reviewed package fixture')
    extras={
      '/app/init':_read_program(ROOT,'build/userspace/init',4*1024*1024),
      '/app/pbc':_read_managed_pbc(ROOT,4*1024*1024),
      '/app/pbc_live_network_witness':_read_program(ROOT,'build/userspace/pbc_live_network_witness',4*1024*1024),
      '/system/libexec/netd':_read_program(ROOT,'build/userspace/netd',4*1024*1024),
      '/system/libexec/pbc_fetcher':_read_program(ROOT,'build/userspace/pbc_fetcher',4*1024*1024),
      '/system/boot-services/netd.toml':(ROOT/'services/boot/netd.toml').read_bytes(),
      '/system/boot-services/pbc-fetcher.toml':(ROOT/'images/minimal/installed-network-v1/pbc-fetcher.toml').read_bytes(),
      '/system/share/network/defaults.toml':(ROOT/'assets/network/defaults.toml').read_bytes(),
      '/system/boot-services/pbc-fetch.v1':policy,
      '/system/boot-services/pbc-roots.dcrt':read_regular(fixture/'roots.dcrt',16*1024),
      '/assets/pbc-live/profile.v1':b'DUNIT-PBC-LIVE-V1\n',
      '/system/services/pbc-proof.toml':b'name = "pbc-proof"\nexec = "/app/pbc_live_network_witness"\nunprivileged = true\nrestart = "never"\ncritical = false\nmax_restarts = 0\n',
    }
    if negative:extras['/assets/pbc-live/expect-refusal']=b'REFUSE\n'
    make_fixture_iso(entries,extras,out,volatile,kernel)

def make_fixture_iso(entries,extras,out,volatile=False,kernel=None,*,console=None):
    if out.exists() or out.is_symlink() or out.resolve().is_relative_to('/dev'):
        raise RuntimeError('fresh regular fixture ISO required')
    if entries.keys()&extras.keys():raise RuntimeError('fixture payload overlap')
    # Deliberately never include the package or review. The only source is the
    # isolated TLS server, and the guest PBC verifies its pinned manifest.
    if any('bzip2' in path for path in entries):raise RuntimeError('stock archive already contains test package')
    out.parent.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='.pbc-network-fixture-',dir=out.parent) as temp:
        work=Path(temp);tree=work/'tree'
        (tree/'boot/limine').mkdir(parents=True);(tree/'EFI/BOOT').mkdir(parents=True)
        (tree/'boot/root-archive.bin').write_bytes(pack(sorted((entries|extras).items())))
        (tree/'boot/kernel.elf').write_bytes(read_regular(kernel or ROOT/'build/kernel.elf',32*1024*1024))
        shutil.copyfile(ROOT/'limine/BOOTX64.EFI',tree/'EFI/BOOT/BOOTX64.EFI')
        shutil.copyfile(ROOT/'limine/limine-uefi-cd.bin',tree/'boot/limine/limine-uefi-cd.bin')
        config=(ROOT/'limine_minimal.conf').read_text()
        for name in ('installer-esp.img','installer-bios.bin'):
            line=f'    module_path: boot():/boot/{name}\n'
            if config.count(line)!=1:raise RuntimeError('unexpected stock config')
            config=config.replace(line,'')
        if config.count('cmdline: mode=terminal\n')!=1:raise RuntimeError('unexpected boot mode')
        if console not in (None, 'live-terminal', 'recovery'):
            raise RuntimeError('invalid console fixture mode')
        mode=('mode=terminal dunit.root='+console if console else
              'mode=gui'+(' dunit.root=live-volatile' if volatile else ''))
        config=config.replace('cmdline: mode=terminal\n','cmdline: '+mode+'\n')
        config=config.replace('interface_branding: Dunit Minimal','interface_branding: Dunit ISOLATED TEST ONLY')
        (tree/'boot/limine/limine.conf').write_text(config)
        staged=work/'fixture.iso'
        subprocess.run(['xorriso','-as','mkisofs','--efi-boot','boot/limine/limine-uefi-cd.bin','-efi-boot-part','--efi-boot-image','--protective-msdos-label',str(tree),'-o',str(staged)],check=True)
        os.link(staged,out,follow_symlinks=False)
    print(out)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--stock',type=Path,required=True);p.add_argument('--fixture',type=Path,required=True);p.add_argument('--out',type=Path,required=True)
    p.add_argument("--negative",action="store_true");p.add_argument("--volatile",action="store_true");p.add_argument("--desktop-archive",type=Path);p.add_argument("--kernel",type=Path);a=p.parse_args();build(a.stock,a.fixture,a.out,a.negative,a.volatile,a.desktop_archive,a.kernel)
