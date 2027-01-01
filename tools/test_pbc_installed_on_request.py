#!/usr/bin/env python3
"""Verify the sealed installed HTTPS worker starts only for an operator request."""
import argparse
import json
import shutil
from pathlib import Path
import tempfile
from test_pbc_installed_package import (
    ROOT, HEAD, CTRL, INSTALL, SOURCE, RUN, DUP, DENY, FSCK, EXIT,
    DONE, CURRENT, SELECTED, CLEAN, DENIED, STOP, FETCH, data_paths, offline)
from pbc_network_fixture import generate
from pack_protected_installer import build as build_protected, make_live_iso, MIB
from test_protected_installer import expect_disk, manifest, run_case, VERIFIED, COMMITTED, SUCCESS, PREVIEW

TRIGGER = '[INIT] pbc-fetcher: operator requested package'
SPAWN = '[INIT] pbc-fetcher: spawn pid='
READY = '[INIT] installed-system-v1: managed terminal spawned pid='
SOURCE_REFUSED = 'installed source compiler context not provisioned; no binary fallback'
FAILED = 'pbc: requested HTTPS package fetch failed'
REPEAT = 'pbc: one-shot package fetch already attempted'


def network(work, iso, fixture, name, mode, commands, waits, required, forbidden, accel):
    data = manifest(commands, waits, required, forbidden)
    data['run'].update(net_pbc_https={'fixture': str(fixture), 'mode': mode},
                       ready_marker=READY, actions=[{'type_text': EXIT},
                                                   {'wait_marker': STOP, 'timeout': 30}])
    run_case(work, iso, 'whole', name, data, accel, installed=True)
    assert json.loads((work / (name+'-run') / 'net-peer.json').read_text())['ok']
    serial = (work / (name+'-run') / 'qemu-serial.log').read_text(errors='replace')
    assert serial.count(TRIGGER) == serial.count(SPAWN) == 1
    assert serial.index(READY) < serial.index(SOURCE_REFUSED) < serial.index(TRIGGER) < serial.index(SPAWN)


def no_candidate(disk):
    assert not any(path==CTRL or path.startswith(CTRL+'/') or path.startswith('var/pbc/pbc-stage-')
                   for path in data_paths(disk))


def test(work, stock, stage, review, accel):
    fixture=work/'fixture'; generate(stage, review, fixture)
    bundle=work/'protected'
    build_protected(ROOT, stock, bundle, network_v1=True, fetch_fixture=fixture, fetch_on_request=True)
    iso=make_live_iso(ROOT, bundle)
    disk=work/'whole.img'
    with disk.open('xb') as f: f.truncate(512*MIB)
    plan,apply='install.dunit nvme0n1 --plan-whole','install.dunit nvme0n1 --apply-whole --yes'
    run_case(work,iso,'whole','apply',manifest([plan,apply],{plan:[PREVIEW],apply:[VERIFIED,COMMITTED,SUCCESS]},
             [PREVIEW,VERIFIED,COMMITTED,SUCCESS],['Persistent filesystem mounted at /persist']),accel)
    expect_disk(work,'whole',bundle,True)

    quiet=manifest([SOURCE,FSCK,EXIT],{SOURCE:[SOURCE_REFUSED],FSCK:[CLEAN],EXIT:[STOP]},
                   [SOURCE_REFUSED,CLEAN,STOP],[TRIGGER,SPAWN,FETCH,SELECTED])
    quiet['run']['ready_marker']=READY
    offline(work,disk,'no-request',quiet,accel)
    expect_disk(work,'whole',bundle,False)
    no_candidate(disk)

    # A missing NIC exercises the request failure path and leaves the shell
    # usable. The next boot should be a fresh request, not a restored grant.
    absent=manifest([INSTALL,DUP,FSCK,EXIT],
                    {INSTALL:[TRIGGER,FAILED],DUP:[REPEAT],FSCK:[CLEAN],EXIT:[STOP]},
                    [TRIGGER,FAILED,REPEAT,CLEAN,STOP],[FETCH,SELECTED,'[PBC-GEN] new empty control'])
    absent['run']['ready_marker']=READY
    for action in absent['run']['command_actions'][INSTALL]: action['timeout']=100
    offline(work,disk,'no-link',absent,accel,cmd_timeout=120)
    expect_disk(work,'whole',bundle,False); no_candidate(disk)

    # The isolated HTTPS peer proves fresh DHCP discovery. Separate these
    # two first-network boots at the same pre-network disk snapshot, rather
    # than mistaking a persisted INIT-REBOOT lease for a broken TLS request.
    before=work/'before-network.img'
    shutil.copyfile(disk,before)
    corrupt='[PBC-FETCH] response identity, size or digest refused'
    network(work,iso,fixture,'corrupt','corrupt',[SOURCE,INSTALL,DUP,FSCK],
            {SOURCE:[SOURCE_REFUSED],INSTALL:[TRIGGER,corrupt,FAILED],DUP:[REPEAT],FSCK:[CLEAN]},
            [SOURCE_REFUSED,TRIGGER,corrupt,FAILED,REPEAT,CLEAN],[FETCH,SELECTED,'[PBC-GEN] new empty control'],accel)
    expect_disk(work,'whole',bundle,False); no_candidate(disk)
    disk.rename(work/'corrupt-disk.img')
    before.rename(disk)

    network(work,iso,fixture,'good','good',[SOURCE,INSTALL,RUN,DUP,DENY,FSCK],
            {SOURCE:[SOURCE_REFUSED],INSTALL:[TRIGGER,FETCH,'[PBC-NET] fresh volatile package input prepared',SELECTED,DONE],
             RUN:[CURRENT,'Version 1.0.8',DONE],DUP:['trusted generation head mismatch','pbc: ordinary PBC operation refused'],
             DENY:[DENIED],FSCK:[CLEAN]},
            [SOURCE_REFUSED,TRIGGER,FETCH,SELECTED,CURRENT,'Version 1.0.8',DENIED,CLEAN],['[PBC-FETCH] refused'],accel)
    expect_disk(work,'whole',bundle,False)
    assert CTRL+'/commit-000001' in data_paths(disk)

    current='pbc current '+HEAD
    cold=manifest([RUN,current,DENY,FSCK,EXIT],{RUN:[CURRENT,'Version 1.0.8',DONE],current:[CURRENT,DONE],
                   DENY:[DENIED],FSCK:[CLEAN],EXIT:[STOP]},[CURRENT,'Version 1.0.8',DENIED,CLEAN,STOP],
                   [TRIGGER,SPAWN,FETCH,SELECTED])
    cold['run']['ready_marker']=READY
    offline(work,disk,'cold',cold,accel)
    expect_disk(work,'whole',bundle,False)
    assert CTRL+'/commit-000001' in data_paths(disk) and CTRL+'/commit-000002' not in data_paths(disk)
    print('[PBC-REQUEST] no boot fetch, no-link and corrupt request refused, valid install and cold offline execution verified')


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for arg in ('stock','stage','review'): p.add_argument('--'+arg,type=Path,required=True)
    p.add_argument('--workdir',type=Path,default=ROOT/'build/pbc-installed-on-request')
    p.add_argument('--accel',choices=('tcg','kvm'),default='tcg')
    args=p.parse_args(); args.workdir.mkdir(parents=True,exist_ok=True)
    test(Path(tempfile.mkdtemp(prefix='pbc-request-',dir=args.workdir.resolve())),args.stock,args.stage,args.review,args.accel)
