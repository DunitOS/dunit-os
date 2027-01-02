#!/usr/bin/env python3
"""Isolated source-download Live capsule: no embedded source or binary package."""
import argparse
import hashlib
from pathlib import Path
from installed_system import _read_program
from check_image_profile import read_archive
from pack_protected_installer import read_regular
from pack_pbc_source_live import source_entries,ROOT,check
from pack_pbc_network_fixture import make_fixture_iso
from pbc_network_fixture import SOURCE_POLICY,SOURCE_PUBLIC_POLICY


def build(stock,capsule,review,restore,builder,fixture,kernel,out,proxy_fixture=False,tamper_fixture=False,desktop_archive=None,sealed_builder=None,on_request=False,expect_request_failure=False):
    if on_request and (sealed_builder is None or tamper_fixture):
        raise RuntimeError('Live source request requires a sealed source-only context')
    if expect_request_failure and not on_request:
        raise RuntimeError('request failure requires on-request fixture')
    entries,extras=source_entries(stock,capsule,review,restore,builder,network=True)
    for path in ("/app/init", "/system/libexec/netd", "/system/boot-services/netd.toml",
                 "/system/share/network/defaults.toml"):
        del entries[path]
    if sealed_builder is not None:
        # Same exact reviewed context and SDK pins, relocated into the
        # already sealed archive-backed libexec namespace. Never add an
        # authority-bearing path or substitute an unreviewed tool.
        moved={}
        for path,data in extras.items():
            if path.startswith('/assets/pbc-live/'):
                dest='/system/libexec/pbc-context/'+path.removeprefix('/assets/pbc-live/')
            elif path.startswith(('/clang-sdk/','/clang-res/')):
                dest='/system/libexec/pbc-context'+path
            elif path.startswith('/app/'):
                dest='/system/libexec/pbc-tools/'+path.removeprefix('/app/')
                if path=='/app/bzip2-build-guest':
                    data=check(sealed_builder,'6ad1248c9271bf0a50b977d58970d92e2ea494035892e850cfcd0a926a279cee',50992,True)
            else:raise RuntimeError('unexpected source context path')
            if dest in moved:raise RuntimeError('sealed source context overlap')
            moved[dest]=data
        extras=moved
    if desktop_archive is not None:
        raw=read_regular(desktop_archive,64*1024*1024)
        if hashlib.sha256(raw).hexdigest()!='f4a470bd818239c63962a879a0e3bcceef9b3062337e0bd489a5570094e949cc':
            raise RuntimeError('unexpected compact desktop fixture')
        entries=read_archive(raw);del entries['/app/init']
        entries['/app/gui_server']=_read_program(ROOT,'build/userspace/gui_server',8*1024*1024)
        entries['/system/libexec/gui_welcome']=_read_program(ROOT,'build/userspace/gui_welcome',8*1024*1024)
    policy=read_regular(fixture/'pbc-fetch.v1',1024)
    if policy!=(SOURCE_PUBLIC_POLICY if proxy_fixture else SOURCE_POLICY):raise RuntimeError('not the explicitly selected source archive endpoint')
    services={
      '/app/init':_read_program(ROOT,'build/userspace/init',4*1024*1024),
      '/app/pbc_live_network_witness':_read_program(ROOT,'build/userspace/pbc_live_network_witness',4*1024*1024),
      '/system/libexec/netd':_read_program(ROOT,'build/userspace/netd',4*1024*1024),
      '/system/libexec/pbc_fetcher':_read_program(ROOT,'build/userspace/pbc_fetcher',4*1024*1024),
      '/system/boot-services/netd.toml':(ROOT/'services/boot/netd.toml').read_bytes(),
      '/system/boot-services/pbc-fetcher.toml':(ROOT/'images/minimal/installed-network-v1/pbc-fetcher.toml').read_bytes(),
      '/system/boot-services/pbc-fetch.v1':policy,
      '/system/boot-services/pbc-roots.dcrt':read_regular(fixture/'roots.dcrt',16*1024),
      '/system/share/network/defaults.toml':(ROOT/'assets/network/defaults.toml').read_bytes(),
      '/system/services/pbc-proof.toml':b'name = "pbc-proof"\nexec = "/app/pbc_live_network_witness"\nunprivileged = true\nrestart = "never"\ncritical = false\nmax_restarts = 0\n',
    }
    if on_request:
        services['/system/boot-services/pbc-fetch-on-request.policy']=services.pop('/system/boot-services/pbc-fetcher.toml')
        if any(path.startswith(('/tmp/','/bzip2-src/')) for path in entries.keys()|extras.keys()|services.keys()):
            raise RuntimeError('request fixture must have a fresh volatile inbox')
    if expect_request_failure:services['/assets/pbc-live/expect-request-failure.v1']=b'REFUSE-REQUEST\n'
    if tamper_fixture:services['/assets/pbc-live/tamper-fetched-source.v1']=b'TAMPER-TEST\n'
    if extras.keys()&services.keys():raise RuntimeError('source/network fixture overlap')
    make_fixture_iso(entries,extras|services,out,volatile=True,kernel=kernel)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for arg in ('stock','capsule','review','restore','builder','fixture','kernel','out'):p.add_argument('--'+arg,type=Path,required=True)
    p.add_argument("--public-proxy-fixture",action="store_true",help="developer-only configured proxy trust, never production");p.add_argument("--tamper-fixture",action="store_true");p.add_argument("--desktop-archive",type=Path);p.add_argument("--sealed-builder",type=Path);p.add_argument("--on-request",action="store_true");p.add_argument("--expect-request-failure",action="store_true");a=p.parse_args();build(a.stock,a.capsule,a.review,a.restore,a.builder,a.fixture,a.kernel,a.out,a.public_proxy_fixture,a.tamper_fixture,a.desktop_archive,a.sealed_builder,a.on_request,a.expect_request_failure)
