#!/usr/bin/env python3
"""Close/relaunch full batches through desktop shortcuts; verify native reaping."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import tomllib

from dunit_cli import ROOT, cargo


def verify(serial, app, batch, cycles, startup):
    recycled = re.findall(r'recycle self-test reaped_to=\d+ reopened=(\d+) ok', serial)
    if len(recycled) != 1:
        raise RuntimeError(f'Expected one completed initial recycle, got {recycled}')
    expected = startup + int(recycled[0]) + batch * cycles
    spawned = re.findall(r'\[SPAWN\] ready pid=(\d+) path=/app/' + re.escape(app)
                         + r' execution=not-started', serial)
    if len(spawned) != expected or len(set(spawned)) != expected:
        raise RuntimeError(f'Expected {expected} unique launches, got {len(spawned)}')
    waits = re.findall(r'\[WAIT\] pid=(\d+) kind=(-?\d+) code=(-?\d+)', serial)
    for pid in spawned:
        statuses = [(kind, code) for child, kind, code in waits if child == pid]
        if statuses != [('0', '0')]:
            raise RuntimeError(f'Child {pid} did not reap exactly once with exit 0: {statuses}')
    exits = serial.count(f'[GUI-EXIT] app={app} kind=0 code=0')
    if exits != expected:
        raise RuntimeError(f'Expected {expected} desktop reaps, got {exits}')
    print(f'[GUI-RECYCLE] {cycles} batches of {batch}: {expected} unique children '
          'launched and reaped with exit 0')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--accel', choices=('kvm', 'tcg'), default='kvm')
    parser.add_argument('--cycles', type=int, default=4, choices=range(1, 33))
    args = parser.parse_args()
    source = (ROOT / 'assets/dwm/test.toml').read_text()
    config = tomllib.loads(source)
    app = next(iter(config['application']))
    binary = config['application'][app].get('exec', app)
    batch = config['layout']['max_windows']
    startup = config['startup']['entries'].count(app)
    source += ('\n[bindings.lifecycle-test-launch]\nscancode = 28\n'
               f'modifiers = "super"\naction = "launch:{app}"\n')
    manifest = json.loads((ROOT / 'tools/gui_smoke_markers.json').read_text())

    def key(code):
        return {'execute': 'send-key', 'arguments': {'keys': [
            {'type': 'qcode', 'data': 'meta_l'}, {'type': 'qcode', 'data': code}],
            'hold-time': 80}}

    actions = [{'delay_ms': 5000}]
    for _ in range(args.cycles):
        for code in ('q', 'ret'):
            for _ in range(batch):
                actions += [key(code), {'delay_ms': 500}]
            actions += [{'delay_ms': 3000}]
    for _ in range(batch):
        actions += [key('q'), {'delay_ms': 500}]
    actions += [{'delay_ms': 5000}]
    manifest['run']['actions'] = actions
    os.environ['RUSTUP_TOOLCHAIN'] = 'nightly'
    os.environ['PATH'] = str(Path(cargo()).parent) + os.pathsep + os.environ['PATH']
    with tempfile.TemporaryDirectory(prefix='dunit-recycle-') as temp:
        temp = Path(temp)
        overlay = temp / 'overlay'
        document = overlay / 'system/share/dwm/default.toml'
        document.parent.mkdir(parents=True)
        document.write_text(source)
        markers = temp / 'markers.json'
        markers.write_text(json.dumps(manifest))
        subprocess.run([cargo(), 'build', '--release', '--features', 'boot-smoke-tests',
            '-Zbuild-std=core,alloc,compiler_builtins',
            '-Zbuild-std-features=compiler-builtins-mem', '-Zjson-target-spec'],
            cwd=ROOT / 'kernel', check=True)
        duration = max(240, args.cycles * batch * 2 + 60)
        result = subprocess.run(['python3', str(ROOT / 'tools/qemu_test.py'), '--build',
            '--initrd-overlay', str(overlay), '--config', 'limine_test_gui.conf',
            '--markers-file', str(markers), '--ready-marker',
            'gui_server: recycle self-test reaped_to=', '--accel', args.accel,
            '--cmd-timeout', str(duration), '--timeout', str(duration + 180),
            '--boot-timeout', '180'], cwd=ROOT)
        if result.returncode:
            return result.returncode
        verify((ROOT / 'build/qemu-serial.full.log').read_text(errors='replace'),
               binary, batch, args.cycles, startup)
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
