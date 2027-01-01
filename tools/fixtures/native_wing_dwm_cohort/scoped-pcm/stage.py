#!/usr/bin/env python3
"""Stage two opt-in OS/PCM controls from tracked assets and real native roles."""
from pathlib import Path
import argparse,hashlib,json,shutil,subprocess
here=Path(__file__).resolve().parent
root=here.parents[3]
ap=argparse.ArgumentParser(description=__doc__);ap.add_argument('--roles',type=Path,required=True);ap.add_argument('--out',type=Path,required=True);args=ap.parse_args()
roles=args.roles.resolve();out=args.out.resolve()
for mode in ('noswap','swap'):
    dest=out/mode;ov=dest/'overlay'
    if dest.exists():raise ValueError('fresh output required')
    inputs={'assets/dwm/default.toml':here/'desktop.toml','system/share/dwm/default.toml':here/'desktop.toml',
        'system/share/dwm/session.toml':root/'assets/dwm/session.toml','system/share/network/defaults.toml':root/'assets/network/defaults.toml',
        'system/boot-services/netd.toml':root/'services/boot/netd.toml','system/boot-services/native-wing-audio.conf':here/'audio.conf',
        'system/boot-services/native-wing-dwm-cohort.conf':here/'cohort.conf'}
    for n in (here/'desktop-assets.txt').read_text().splitlines():
        p=Path(n)
        if p.is_absolute() or '..' in p.parts or p.parts[0]!='assets' or n in inputs:raise ValueError('invalid asset manifest')
        inputs[n]=root/n
    executables={'app/init':'init','app/gui_shbuf_peer':'gui_shbuf_peer','system/libexec/wing-native-dwm':'dwm',
        'system/libexec/netd':'netd','system/libexec/wing-native-pcm-service':'pcm-service'}
    for role in ('web','ui','network'):executables['system/libexec/wing-native-'+role]=mode+'-'+role
    subprocess.run(['python3',root/'tools/check_userspace_elf.py',*[roles/r for r in executables.values()]],check=True)
    inputs.update({n:roles/r for n,r in executables.items()})
    if len(inputs)!=113 or any(not p.is_file() or p.is_symlink() for p in inputs.values()):raise ValueError('incomplete or indirect inputs')
    for n,src in inputs.items():
        p=ov/n;p.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(src,p)
    hashes={n:hashlib.sha256((ov/n).read_bytes()).hexdigest() for n in sorted(inputs)}
    (dest/'overlay.sha256').write_text(''.join(f'{h}  {n}\n' for n,h in hashes.items()))
    m=json.loads((here/'swap-markers.json').read_text())
    for a in m['run']['actions']:
        if a.get('execute')=='screendump':a['arguments']['filename']=str(dest/Path(a['arguments']['filename']).name)
    if mode=='noswap':
        swap_only=['WING-DWM-COHORT: replacement actual old=','WING-DWM-COHORT: replacement old actual wait kind=0 code=0 old=',
            'WING_REPLACEMENT_FIXTURE NET actual second peer exchange, old peer EOF, same Network responds',
            'WING_REPLACEMENT_FIXTURE actual transitioned peer exchange; PID1 old reap confirmed; unchanged Network still live',
            'WING-COHORT: reaped role=WebReplacement kind=0 code=0','WING_PAIR_FIXTURE replacement real PCM HELLO on sole fd23','WING_PAIR_FIXTURE replacement real PCM STATUS after old wait']
        for item in swap_only:m['required'].remove(item)
        m['forbidden']+=swap_only
        m['required']=[x.replace('reaped actual roles=5','reaped actual roles=4') for x in m['required']]
        for a in m['run']['actions']:
            if 'wait_marker' in a:a['wait_marker']=a['wait_marker'].replace('reaped actual roles=5','reaped actual roles=4')
    (dest/'markers.json').write_text(json.dumps(m,indent=2)+'\n')
