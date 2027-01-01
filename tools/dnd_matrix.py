"""Explicit production source × receiver matrix and native QMP action builder."""
import json
import os
from collections import Counter
from pathlib import Path
import tomllib
from image_profile import load_profile
ROOT=Path(__file__).resolve().parents[1]
MATRIX=ROOT/'tools/dnd_matrix.json'
REGISTRY=ROOT/'assets/dwm/default.toml'

# Native widget hit points measured at the committed 500x600 client size.
# Distinct seeds provide real selected glyphs at those same points.
TEXT_CONTROLS={
    'gui_browser': (62,37,'browser'),
    'gui_editor': (30,87,'editor'),
    'gui_reader': (95,51,'reader'),
}
# Files opens in Icon view. Its compact 500px layout omits Places, so
# the first tile is local x=63, y=66 rather than the old list hit point.
FILES_FIRST=(63,66)
# Actual Settings SDK layout at 500x600: Profile navigation and the
# visible beginning of its path input. See compact_profile_transfer_geometry.
SETTINGS_PROFILE_PAGE=(60,501)
SETTINGS_PROFILE_INPUT=(280,100)
SETTINGS_PROFILE_GLYPH=(269,100)
RENAME_ALIAS='m77_t_files_rename'
RENAME_DIRECTORY='/tmp/matrix-rename-target'
IMAGE_ALIAS='m77_s_image_files'
IMAGE_PATH='/tmp/matrix-source-image/item.png'
IMAGE_MARKER=f'[GUI-IMAGE] transfer loaded {IMAGE_PATH} 2x1'
# A fixed 2x1 RGB PNG (red, green), with no dependencies on desktop artwork.
IMAGE_FIXTURE=bytes.fromhex(
    '89504e470d0a1a0a0000000d49484452000000020000000108020000007b40e8dd'
    '0000000f49444154789c63f8cfc0c0f09f010007ff01ff017f89a70000000049454e44ae426082'
)

def outcome(source,target):
    if source=='none':return 'unsupported_source'
    if target=='none':return 'unsupported_target'
    if target=='image_files':return 'image_open' if source=='files' else 'unsupported_target'
    if source=='files' and target=='files_or_filename':return 'file_copy'
    return 'text'

def load():
    data=json.loads(MATRIX.read_text())
    # The catalog also labels sealed boot clients. They cannot be launched
    # as ordinary public aliases, and their live behavior has separate
    # acceptance coverage (test_live_welcome.py).
    sealed={f'/system/libexec/{name}' for name in load_profile('dwm').get('libexec', [])}
    registry=tomllib.loads(REGISTRY.read_text())['application']
    registered={app for app,cfg in registry.items() if cfg.get('exec') not in sealed}
    apps=data['applications']
    if set(apps)!=registered:
        raise ValueError(f'DnD matrix application coverage differs: missing={registered-set(apps)}, stale={set(apps)-registered}')
    for app,roles in apps.items():
        if (roles['source'] not in {'none','text','files'} or
                roles['target'] not in {'none','files_or_filename','terminal','field','image_files'}):
            raise ValueError(f'Unsupported DnD application roles: {app}: {roles}')
    pairs=[(cell['source'],cell['target']) for cell in data['cells']]
    if len(pairs)!=len(set(pairs)) or set(pairs)!={(a,b) for a in apps for b in apps}:
        raise ValueError('DnD matrix must declare each ordered production application pair exactly once')
    for cell in data['cells']:
        source=apps[cell['source']]['source'];target=apps[cell['target']]['target']
        expected=outcome(source,target)
        if cell['expected']!=expected:raise ValueError(f'Contradictory matrix cell: {cell}')
    return data

def prepare(overlay, *, diagnostics_dir=None):
    data=load();apps=list(data['applications']);cases=data['cells']
    selected=os.environ.get('DUNIT_MATRIX_CASES')
    if selected:
        wanted=set(selected.split(','));cases=[c for c in cases if f"{c['source']}->{c['target']}" in wanted]
        if len(cases)!=len(wanted):raise ValueError('Unknown selected matrix cell')
    widget_diagnostics=os.environ.get('DUNIT_MATRIX_WIDGET_DIAGNOSTICS')=='1'
    capture_dir = overlay.parent
    if widget_diagnostics and diagnostics_dir is not None:
        capture_dir = Path(diagnostics_dir)
        capture_dir.mkdir(exist_ok=False)
    quoted_files=os.environ.get('DUNIT_MATRIX_QUOTED')=='1'
    if quoted_files and (len(cases)!=1 or cases[0]['source']!='gui_files' or cases[0]['target']!='gui_terminal'):raise ValueError('Quoted path proof requires Files to Terminal')
    source_leaf="файл 'quoted'.txt" if quoted_files else 'item'
    move_files=os.environ.get('DUNIT_MATRIX_MOVE')=='1'
    if move_files and (len(cases)!=1 or cases[0]['expected']!='file_copy'):raise ValueError('Move proof requires exactly one file receiver cell')
    image_open=any(cell['expected']=='image_open' for cell in cases)
    rename_target=any(cell['target']=='gui_files' and cell['expected']!='file_copy' for cell in cases)
    aliases=[(f'm77_{role}_{app}',app,x) for role,x in [('s',100),('t',600)] for app in apps]
    if image_open:aliases.append((IMAGE_ALIAS,'gui_files',100))
    if rename_target:aliases.append((RENAME_ALIAS,'gui_files',600))
    ids=['sdk_matrix_fixture']+[identity for identity,_,_ in aliases]
    config=['[meta]','schema_version=2','[startup]','entries=["sdk_matrix_fixture"]','self_test=false',
        '[session]','restore=false','[layout]','max_windows=8','traffic_lights=true',
        '[transfers]','trace=true','[effects]','anim=false','[widgets]','enabled=false','[notifications]','enabled=false',
        '[panels.dock]','edge="top"','size=44','children=["apps"]','[components.apps]',
        'kind="apps"','size=40','gap=4','entries='+json.dumps(ids),
        '[rules.observer]','app="sdk_matrix_fixture"','x=1200','y=100','width=240','height=120','floating=true']
    for identity,app,x in aliases:
        metadata=overlay/'system/share/dunit/apps'/identity/'dunit.toml';metadata.parent.mkdir(parents=True)
        metadata.write_text(f'schema_version=1\n[application]\nid="{identity}"\nname="{identity}"\nkind="gui"\nbinary="{app}"\nicon="/assets/icons/monitor.rgba"\ncapabilities=[]\n')
        config += [f'[rules.{identity}]',f'app="{identity}"',f'x={x}','y=100','width=500','height=600','floating=true']
        if app=='gui_files':
            if identity==IMAGE_ALIAS:path=IMAGE_PATH.rsplit('/',1)[0]
            elif identity==RENAME_ALIAS:path=RENAME_DIRECTORY
            else:path='/tmp/matrix-source' if x==100 else '/tmp/matrix-target'
            config += [f'[application.{identity}]','arguments='+json.dumps([path])]
    document='\n'.join(config)+'\n'
    (overlay/'sdk-matrix.toml').write_text(document)
    # This private ISO owns its catalog. Seed it with the same test config
    # rather than merge our role aliases into the shipping canonical registry.
    for path in ('assets/dwm/default.toml','system/share/dwm/default.toml'):
        desktop=overlay/path
        desktop.parent.mkdir(parents=True,exist_ok=True)
        desktop.write_text(document)
    for path,contents in [('tmp/matrix-source/'+source_leaf,'matrix-file'),('tmp/matrix-target/.anchor','anchor')]:
        file=overlay/path;file.parent.mkdir(parents=True,exist_ok=True);file.write_text(contents)
    if rename_target:
        # Files-to-Files really mutates its own directory. Keep that state
        # out of later filename tests so the sole Rename candidate is .anchor.
        anchor=overlay/RENAME_DIRECTORY.lstrip('/')/'.anchor'
        anchor.parent.mkdir(parents=True)
        anchor.write_text('anchor')
    if move_files:
        (overlay/'tmp/matrix-source/item2').write_text('second-file')
    if image_open:
        image=overlay/IMAGE_PATH.lstrip('/')
        image.parent.mkdir(parents=True)
        image.write_bytes(IMAGE_FIXTURE)
    def value(src):
        if src in TEXT_CONTROLS:return TEXT_CONTROLS[src][2]
        return '/tmp/matrix-source/'+source_leaf if src=='gui_files' else '15' if src=='gui_calc' else '0'
    rows=[]
    for slot,cell in enumerate(data['cells'],1):
        src,dst=cell['source'],cell['target'];positive=cell['expected'] in ('text','file_copy')
        mode='file' if cell['expected']=='file_copy' else 'terminal' if dst=='gui_terminal' else 'clipboard'
        expected=('matrix-file' if mode=='file' else f'm{slot}: '+value(src) if mode=='terminal' and positive else f'm{slot}:' if mode=='terminal' else value(src) if positive else 'm77-empty')
        rows.append('\t'.join([src,dst,mode,expected]))
    actions=[];counts=Counter();exits=Counter();position=[0,0];completed=0;published=0;offered=0;profile_pages=0
    def motion(x,y,n=1):actions.append({'relative_motion':{'x':x,'y':y,'repeat':n,'interval':0.012}})
    motion(-127,-127,24)
    def move(x,y):
        while position!=[x,y]:
            dx=max(-127,min(127,x-position[0]));dy=max(-127,min(127,y-position[1]));motion(dx,dy);position[0]+=dx;position[1]+=dy
    def wait(marker,count=1,timeout=45):actions.append({'wait_marker':marker,'occurrences':count,'timeout':timeout})
    def delay(ms=180):actions.append({'delay_ms':ms})
    def button(down,which='left'):actions.append({'execute':'input-send-event','arguments':{'events':[{'type':'btn','data':{'down':down,'button':which}}]}})
    def click(x,y,which='left'):move(x,y);button(True,which);button(False,which);delay(100)
    def key(*keys,spacing=60):
        # send-key's release timer uses guest virtual time. Under TCG it can
        # overlap the next wall-clock action; inject ordered make/break instead.
        def edges(down,names):
            return {'execute':'input-send-event','arguments':{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}} for name in names]}}
        actions.append(edges(True,keys));delay(spacing)
        actions.append(edges(False,reversed(keys)));delay(spacing)
    def type_widget_seed(text):
        # Keep each controlled field edit separate across redraws instead of
        # typing through send-key's guest-timed action queue.
        for ch in text:
            if ch=='-':code='minus'
            elif 'a'<=ch<='z' or '0'<=ch<='9':code=ch
            else:raise ValueError('Widget seed requires supported plain QCodes')
            key(code,spacing=100)
    def type_text(text,submit=False):actions.append({'type_text':text,'submit':submit,'key_interval_ms':50});delay()
    def screenshot(name):actions.append({'execute':'screendump','arguments':{'filename':str(capture_dir/f'm77-matrix-{name}.ppm')}})
    def focus(identity):click(26+44*ids.index(identity),22)
    def choose_case(index):
        focus('sdk_matrix_fixture');key('g')
        for digit in str(index-1):key(digit)
        key('ret')
    def launch(identity,timeout):
        focus(identity);counts[identity]+=1;wait('[GUI-PRESENT] app='+identity,counts[identity],timeout);wait('[GUI-SIZE] app='+identity+' width=500 height=600',counts[identity])
    def close(identity,x):
        click(x+18,84);exits[identity]+=1;wait('[GUI-EXIT] app='+identity+' kind=0 code=0',exits[identity])
    def control(down):actions.append({'execute':'input-send-event','arguments':{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':'ctrl'}}}]}})
    def field(app,x):
        lx,ly,_=TEXT_CONTROLS[app]
        return x+lx,100+ly
    # The normal Browser starts before its window is visible and can wait for
    # the network bridge. Reuse its live windows, not a modified test binary.
    def activate(identity,app):
        if app=='gui_browser' and counts[identity]:
            focus(identity)
        else:
            launch(identity,95 if app=='gui_browser' else 45)
    wait('[MATRIX] observer ready')
    for cell in cases:
        src,dst=cell['source'],cell['target']
        opens_image=cell['expected']=='image_open'
        source_id=IMAGE_ALIAS if opens_image else f'm77_s_{src}'
        target_id=RENAME_ALIAS if dst=='gui_files' and cell['expected']!='file_copy' else f'm77_t_{dst}'
        positive=cell['expected'] in ('text','file_copy','image_open')
        mode='file' if cell['expected']=='file_copy' else 'terminal' if dst=='gui_terminal' else 'clipboard'
        case_index=data['cells'].index(cell)+1
        activate(source_id,src);activate(target_id,dst)
        # Prepare an empty receiving field or an actual shell echo command.
        if dst=='gui_settings':
            click(600+SETTINGS_PROFILE_PAGE[0],100+SETTINGS_PROFILE_PAGE[1]);profile_pages+=1;wait('gui_settings: page 12',profile_pages)
            click(600+SETTINGS_PROFILE_INPUT[0],100+SETTINGS_PROFILE_INPUT[1]);key('ctrl','a');key('backspace')
        elif dst=='gui_files' and cell['expected']!='file_copy':
            # Select the existing file; the real menu's enabled rows start
            # Open, Edit, New Folder, Rename. The SDK focuses the dialog input.
            # The anchor is deliberately hidden; reveal it with the real
            # browser command before selecting it. Keep the exact clipboard
            # readback of .anchor (and the negative sentinel) unchanged.
            key('ctrl','h')
            key('home');click(600+FILES_FIRST[0],100+FILES_FIRST[1],'right');key('home')
            if widget_diagnostics:screenshot(f'{case_index}-files-menu')
            for _ in range(3):key('down')
            if widget_diagnostics:screenshot(f'{case_index}-files-menu-choice')
            # The SDK accepts Space on a popup, whereas Files also interprets
            # raw Enter in Browse as Open/Preview even across SDK routing.
            key('spc')
            if widget_diagnostics:screenshot(f'{case_index}-files-rename')
            if not positive:
                key('ctrl','a');type_widget_seed('m77-empty')
            # A fresh copy of the exact field (not a file capability export)
            # proves the dialog is ready before any drag is attempted.
            key('ctrl','a')
            if widget_diagnostics:screenshot(f'{case_index}-files-before-copy')
            key('ctrl','c');published+=1
            wait('[XFR] clipboard transfer=',published)
            choose_case(case_index);key('r')
            wait(f'[MATRIX] Files rename field ready for case {case_index}')
            completed+=1
            focus(target_id)
            if positive:
                key('ctrl','a');key('backspace')
        elif dst=='gui_terminal':
            click(900,400);key('ctrl','u');type_text(f'echo m{case_index}: ')
            # Readline redraws with ANSI/prompt prefixes. The unique command
            # text is the readiness marker; the file below still proves output.
            wait(f'echo m{case_index}: ')
        elif dst in TEXT_CONTROLS:
            if widget_diagnostics:screenshot(f'{case_index}-{dst}-before-target')
            click(*field(dst,600));key('ctrl','a');key('backspace')
            if widget_diagnostics:screenshot(f'{case_index}-{dst}-after-target')
        focus(source_id)
        if src in TEXT_CONTROLS:
            if widget_diagnostics:screenshot(f'{case_index}-{src}-before-source')
            click(*field(src,100));key('ctrl','a');type_widget_seed(value(src));key('ctrl','a')
            if widget_diagnostics:screenshot(f'{case_index}-{src}-after-source')
            key('ctrl','c');published+=1;wait('[XFR] clipboard transfer=',published)
        elif src=='gui_settings':
            click(100+SETTINGS_PROFILE_PAGE[0],100+SETTINGS_PROFILE_PAGE[1]);profile_pages+=1;wait('gui_settings: page 12',profile_pages)
            click(100+SETTINGS_PROFILE_INPUT[0],100+SETTINGS_PROFILE_INPUT[1]);key('ctrl','a');type_text('0');key('ctrl','a')
            # Verify the source selection was processed before testing drag.
            key('ctrl','c');published+=1;wait('[XFR] clipboard transfer=',published)
        elif src=='gui_calc':
            # Enter remains Equals even after a native SDK button gained focus.
            click(150,390);key('esc');type_text('12+3',True)
        elif src=='gui_terminal':
            click(150,150);key('ctrl','l');type_text('echo 0',True);delay(250)
            move(109,132);button(True);move(117,132);button(False);delay()
        elif src=='gui_files':
            click(100+FILES_FIRST[0],100+FILES_FIRST[1])
            if move_files:
                key('ctrl','a');key('ctrl','c');published+=1
                wait('[XFR] clipboard transfer=',published)
        choose_case(case_index);key('n');wait(f'[MATRIX] case {case_index} ready');published+=1
        if move_files:key('m');wait('[MATRIX] multi-file move armed')
        focus(source_id)
        # Keep each narrow-glyph pointer gesture independent of earlier cases.
        motion(-127,-127,24);position[:]=[0,0]
        sx,sy=(100+SETTINGS_PROFILE_GLYPH[0],100+SETTINGS_PROFILE_GLYPH[1]) if src=='gui_settings' else (109,132) if src=='gui_terminal' else (100+FILES_FIRST[0],100+FILES_FIRST[1]) if src=='gui_files' else (150,150)
        tx,ty=(600+SETTINGS_PROFILE_INPUT[0],100+SETTINGS_PROFILE_INPUT[1]) if dst=='gui_settings' else (900,300) if dst=='gui_files' and cell['expected']=='file_copy' else (710,400) if dst=='gui_files' else (900,400)
        if src in TEXT_CONTROLS:sx,sy=field(src,100)
        if dst in TEXT_CONTROLS:tx,ty=field(dst,600)
        move(sx,sy);screenshot('source');button(True);move(sx+20,sy)
        if data['applications'][src]['source']!='none':
            offered+=1;wait(' kind=DragOffer transfer=0',offered)
        else:delay(180)
        if not move_files:control(True)
        move(tx,ty);delay(250)
        if positive:
            # The real target can reject an intermediate glyph hit and only
            # accept after its deferred redraw. Do not release the button
            # before the broker has accepted the current transfer/peer.
            actions.append({'wait_drag_ready':{'case': case_index, 'target_x': tx-600}, 'timeout': 15})
        screenshot('drop');button(False)
        if not move_files:control(False)
        if positive:
            completed+=1;wait(' kind=Complete transfer=',completed)
        if opens_image:wait(IMAGE_MARKER)
        delay(180)
        focus(target_id)
        if dst=='gui_terminal':type_text(' > /tmp/matrix-result',True);wait(f'[MATRIX] filesystem case {case_index} ready')
        elif mode=='file':wait(f'[MATRIX] filesystem case {case_index} ready')
        elif (dst in ('gui_files','gui_settings') or dst in TEXT_CONTROLS) and mode=='clipboard':
            # Read back the known input. Empty fields must not overwrite the
            # observer's clipboard sentinel in negative cases.
            if dst in TEXT_CONTROLS:click(*field(dst,600))
            key('ctrl','a');key('ctrl','c')
            if positive or dst=='gui_files':
                published+=1;wait('[XFR] clipboard transfer=',published)
        screenshot('before')
        focus('sdk_matrix_fixture');key('v');wait(f'[DND] {src}->{dst} ok')
        if mode=='clipboard':completed+=1
        if move_files:wait('[DND] multi-file native move ok')
        if src!='gui_browser':close(source_id,100)
        if dst!='gui_browser':close(target_id,600)
    for role,x in [('s',100),('t',600)]:
        identity=f'm77_{role}_gui_browser'
        if counts[identity]:focus(identity);close(identity,x)
    focus('sdk_matrix_fixture');key('q');wait('[MATRIX] all selected native cells checked')
    (overlay/'sdk-matrix.tsv').write_text('\n'.join(rows)+'\n')
    markers={'run':{'config':'limine_test_terminal.conf','cmd':['exec /app/setup import-desktop /sdk-matrix.toml','exec /app/gui_server'],
        'command_actions':{'exec /app/gui_server':actions}},
        'required':[{'marker':m,'claim':m,'source':'tools/fixtures/sdk_matrix.rs'} for m in ['[TERM-007] Starting main loop','[MATRIX] all selected native cells checked']+[f"[DND] {c['source']}->{c['target']} ok" for c in cases]],
        'forbidden':[{'marker':m,'why':'Native matrix failure','source':'tools/fixtures/sdk_matrix.rs'} for m in ['[PANIC]','[USER-FAULT]','[SDK] PANIC','application failed:','gui_server: FAIL','gui_files: PANIC','gui_settings: PANIC','gui_calc: PANIC','gui_terminal: PANIC']]}
    for cell in cases:
        if cell['target']=='gui_files' and cell['expected']!='file_copy':
            index=data['cells'].index(cell)+1
            markers['required'].append({
                'marker':f'[MATRIX] Files rename field ready for case {index}',
                'claim':'Before the attempted drag, read the exact active Files rename field',
                'source':'tools/fixtures/sdk_matrix.rs',
            })
    if image_open:
        image_cell=next(cell for cell in cases if cell['expected']=='image_open')
        markers['required'].append({
            'marker':IMAGE_MARKER,
            'after':f"[MATRIX] case {data['cells'].index(image_cell)+1} ready",
            'claim':'Real Image Viewer decoded the dropped capability-backed PNG',
            'source':'userspace/system_apps/gui_image/src/main.rs',
        })
    if move_files:markers['required'].append({'marker':'[DND] multi-file native move ok','claim':'Two real source inodes moved through Files and broker; neither source remains','source':'tools/fixtures/sdk_matrix.rs'})
    path=overlay.parent/'matrix-markers.json';path.write_text(json.dumps(markers,indent=2)+'\n');return path

def verify_image_transfers(serial,markers):
    """Require the real viewer to open exactly the selected Files-to-Image input."""
    proof=next((record for record in markers['required'] if record['marker']==IMAGE_MARKER),None)
    actual=[line for line in serial.splitlines() if '[GUI-IMAGE] transfer loaded ' in line]
    if proof is None:
        if actual:raise ValueError('Unexpected Image Viewer load in a negative-only matrix run')
        return
    if len(actual)!=1 or not actual[0].endswith(IMAGE_MARKER):
        raise ValueError(f'Expected exactly one successful native image decode: {actual}')
    start=serial.find(proof['after'])
    result=serial.find('[DND] gui_files->gui_image ok')
    if not 0<=start<serial.index(IMAGE_MARKER)<result:
        raise ValueError('Native image decode occurred outside the matching matrix case')

if __name__=='__main__':
    data=load();print(f"DnD application coverage: {len(data['applications'])} applications, {len(data['cells'])} explicit cells")
