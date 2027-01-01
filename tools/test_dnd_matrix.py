"""Coverage/schema checks for the real application matrix, without booting."""
import json
from pathlib import Path
import struct
import tempfile
import unittest
import zlib
from unittest.mock import patch
import dnd_matrix
from dnd_matrix_trace import diagnose, ready_to_drop
from dunit_manifest import parse_manifest

class MatrixTests(unittest.TestCase):
    def test_all_ordered_application_pairs_are_explicit(self):
        data=dnd_matrix.load();self.assertEqual(len(data['cells']),len(data['applications'])**2)
    def mutate(self,change):
        with tempfile.TemporaryDirectory() as folder:
            path=Path(folder)/'matrix.json';data=json.loads(dnd_matrix.MATRIX.read_text());change(data);path.write_text(json.dumps(data))
            with patch.object(dnd_matrix,'MATRIX',path):
                with self.assertRaises(ValueError):dnd_matrix.load()
    def test_new_application_without_matrix_entry_fails(self):
        with tempfile.TemporaryDirectory() as folder:
            registry=Path(folder)/'desktop.toml'
            registry.write_text(dnd_matrix.REGISTRY.read_text()+'\n[application.untracked]\nexec="/app/new_gui"\n')
            with patch.object(dnd_matrix,'REGISTRY',registry):
                with self.assertRaisesRegex(ValueError,'untracked'):dnd_matrix.load()
    def test_sealed_live_client_is_not_a_public_alias(self):
        data=dnd_matrix.load()
        self.assertNotIn('gui_welcome',data['applications'])
        self.assertIn('gui_welcome',dnd_matrix.REGISTRY.read_text())
        with tempfile.TemporaryDirectory() as folder:
            registry=Path(folder)/'desktop.toml'
            registry.write_text(dnd_matrix.REGISTRY.read_text().replace(
                'exec = "/system/libexec/gui_welcome"', 'exec = "/app/gui_welcome"'))
            with patch.object(dnd_matrix,'REGISTRY',registry):
                with self.assertRaisesRegex(ValueError,'gui_welcome'): dnd_matrix.load()

    def test_missing_cell_fails(self):self.mutate(lambda data:data['cells'].pop())
    def test_duplicate_cell_fails(self):self.mutate(lambda data:data['cells'].append(data['cells'][0]))
    def test_contradictory_expected_result_fails(self):self.mutate(lambda data:data['cells'][0].update(expected='text'))
    def test_new_roles_are_typed_and_directional(self):
        data=dnd_matrix.load()
        self.assertEqual(len(data['applications']),11)
        cells={(c['source'],c['target']):c['expected'] for c in data['cells']}
        for app in ('gui_browser','gui_editor','gui_reader'):
            self.assertEqual(cells[app,'gui_terminal'],'text')
            self.assertEqual(cells['gui_files',app],'text')
            self.assertEqual(cells[app,app],'text')
            self.assertEqual(cells[app,'gui_image'],'unsupported_target')
        self.assertEqual(cells['gui_files','gui_image'],'image_open')
        self.assertEqual(cells['gui_image','gui_files'],'unsupported_source')
        self.assertEqual(cells['gui_files','gui_files'],'file_copy')

    def test_unrecognized_app_role_fails(self):
        self.mutate(lambda data:data['applications']['gui_image'].update(target='files'))

    def test_browser_roles_reset_text_and_reuse_only_the_real_windows(self):
        with tempfile.TemporaryDirectory() as folder:
            overlay=Path(folder)/'overlay';overlay.mkdir()
            env={'DUNIT_MATRIX_CASES':'gui_browser->gui_browser,gui_browser->gui_editor,gui_reader->gui_browser'}
            with patch.dict('os.environ',env,clear=True):markers=dnd_matrix.prepare(overlay)
            actions=json.loads(markers.read_text())['run']['command_actions']['exec /app/gui_server']
            for side in ('s','t'):
                result=[a for a in actions if a.get('wait_marker')==f'[GUI-PRESENT] app=m77_{side}_gui_browser']
                self.assertEqual(len(result),1)
                self.assertEqual(result[0]['occurrences'],1)
                manifest=overlay/'system/share/dunit/apps'/f'm77_{side}_gui_browser'/'dunit.toml'
                self.assertIn('binary="gui_browser"',manifest.read_text())
                self.assertIn('capabilities=[]',manifest.read_text())
            single_letter_makes=[]
            for index,action in enumerate(actions[:-1]):
                events=action.get('arguments',{}).get('events',[])
                if (actions[index+1]=={'delay_ms':100} and len(events)==1 and
                        events[0]['type']=='key' and events[0]['data']['down']):
                    code=events[0]['data']['key']['data']
                    if len(code)==1 and 'a'<=code<='z':single_letter_makes.append(code)
            self.assertEqual(''.join(single_letter_makes),'browserbrowserreader')
            self.assertFalse(any(a.get('type_text') in ('browser','reader') for a in actions))
            rows=(overlay/'sdk-matrix.tsv').read_text()
            self.assertIn('gui_browser\tgui_editor\tclipboard\tbrowser',rows)
            self.assertIn('gui_reader\tgui_browser\tclipboard\treader',rows)

    def test_image_case_has_decodable_fixture_and_ordered_native_proof(self):
        with tempfile.TemporaryDirectory() as folder:
            overlay=Path(folder)/'overlay';overlay.mkdir()
            env={'DUNIT_MATRIX_CASES':'gui_files->gui_image,gui_editor->gui_image'}
            with patch.dict('os.environ',env,clear=True):markers=dnd_matrix.prepare(overlay)
            data=json.loads(markers.read_text())
            marker=dnd_matrix.IMAGE_MARKER
            proof=next(record for record in data['required'] if record['marker']==marker)
            begin=proof['after']
            end='[DND] gui_files->gui_image ok'
            dnd_matrix.verify_image_transfers('\n'.join((begin,marker,end)),data)
            for lines in ((begin,end),(marker,begin,end),(begin,marker,end,marker),
                          (begin,marker.replace('2x1','1x2'),end)):
                with self.assertRaises(ValueError):dnd_matrix.verify_image_transfers('\n'.join(lines),data)
            actions=data['run']['command_actions']['exec /app/gui_server']
            self.assertTrue(any(a.get('wait_marker')==marker for a in actions))
            manifest=overlay/'system/share/dunit/apps'/dnd_matrix.IMAGE_ALIAS/'dunit.toml'
            self.assertIn('binary="gui_files"',manifest.read_text())
            self.assertIn(dnd_matrix.IMAGE_PATH.rsplit('/',1)[0],(overlay/'sdk-matrix.toml').read_text())
            image=(overlay/dnd_matrix.IMAGE_PATH.lstrip('/')).read_bytes()
            self.assertEqual(image[:8],b'\x89PNG\r\n\x1a\n')
            offset=8
            chunks={}
            while offset<len(image):
                size,kind=struct.unpack_from('>I4s',image,offset)
                body=image[offset+8:offset+8+size]
                self.assertEqual(struct.unpack_from('>I',image,offset+8+size)[0],zlib.crc32(kind+body))
                chunks[kind]=body
                offset+=12+size
            self.assertEqual(offset,len(image))
            self.assertEqual(struct.unpack_from('>II',chunks[b'IHDR']),(2,1))
            self.assertEqual(zlib.decompress(chunks[b'IDAT']),b'\0\xff\0\0\0\xff\0')
            self.assertEqual((overlay/'tmp/matrix-source/item').read_bytes(),b'matrix-file')

    def test_negative_image_case_rejects_any_native_image_load(self):
        with tempfile.TemporaryDirectory() as folder:
            overlay=Path(folder)/'overlay';overlay.mkdir()
            env={'DUNIT_MATRIX_CASES':'gui_editor->gui_image'}
            with patch.dict('os.environ',env,clear=True):markers=dnd_matrix.prepare(overlay)
            data=json.loads(markers.read_text())
            self.assertFalse((overlay/dnd_matrix.IMAGE_PATH.lstrip('/')).exists())
            dnd_matrix.verify_image_transfers('[DND] gui_editor->gui_image ok',data)
            with self.assertRaises(ValueError):
                dnd_matrix.verify_image_transfers(dnd_matrix.IMAGE_MARKER,data)

    def test_matrix_overlay_uses_a_bounded_private_catalog_at_boot(self):
        with tempfile.TemporaryDirectory() as folder:
            overlay=Path(folder)/'overlay';overlay.mkdir()
            with patch.dict('os.environ',{},clear=True):dnd_matrix.prepare(overlay)
            picked=(overlay/'sdk-matrix.toml').read_text()
            for path in ('assets/dwm/default.toml','system/share/dwm/default.toml'):
                self.assertEqual((overlay/path).read_text(),picked)
            catalog=overlay/'system/share/dunit/apps'
            # The observer is packed by the companion SDK fixture runner.
            self.assertEqual(len(list(catalog.glob('*/dunit.toml')))+1,25)
            self.assertNotIn('[application.gui_image]',picked)

    def test_files_readiness_and_fresh_negative_field_check_are_separate(self):
        with tempfile.TemporaryDirectory() as folder:
            overlay=Path(folder)/'overlay';overlay.mkdir()
            env={'DUNIT_MATRIX_CASES':'gui_client->gui_files,gui_calc->gui_files,gui_files->gui_files'}
            with patch.dict('os.environ',env,clear=True):markers=dnd_matrix.prepare(overlay)
            data=json.loads(markers.read_text())
            actions=data['run']['command_actions']['exec /app/gui_server']
            specs=dnd_matrix.load()['cells']
            for source in ('gui_client','gui_calc'):
                pair=source,'gui_files'
                slot=next(i for i,cell in enumerate(specs,1) if (cell['source'],cell['target'])==pair)
                readiness=f'[MATRIX] Files rename field ready for case {slot}'
                drag_ready=f'[MATRIX] case {slot} ready'
                result=f'[DND] {source}->gui_files ok'
                waits=[a.get('wait_marker') for a in actions]
                readiness_index=waits.index(readiness)
                case_start=waits.index(drag_ready)
                case_end=waits.index(result)
                self.assertLess(readiness_index,case_start)
                self.assertLess(case_start,case_end)
                required={entry['marker'] for entry in data['required']}
                self.assertIn(readiness,required)
                self.assertIn(result,required)
                self.assertIn('[XFR] clipboard transfer=',waits[case_start:case_end])
            rows=(overlay/'sdk-matrix.tsv').read_text()
            self.assertIn('gui_client\tgui_files\tclipboard\tm77-empty',rows)
            self.assertIn('gui_calc\tgui_files\tclipboard\t15',rows)
            self.assertIn('gui_files\tgui_files\tfile\tmatrix-file',rows)
            self.assertEqual(len([r for r in data['required'] if 'Files rename field ready' in r['marker']]),2)
            alias=overlay/'system/share/dunit/apps'/dnd_matrix.RENAME_ALIAS/'dunit.toml'
            self.assertIn('binary="gui_files"',alias.read_text())
            config=(overlay/'sdk-matrix.toml').read_text()
            self.assertIn(f'[application.{dnd_matrix.RENAME_ALIAS}]\narguments=["{dnd_matrix.RENAME_DIRECTORY}"]',config)
            self.assertIn('[application.m77_t_gui_files]\narguments=["/tmp/matrix-target"]',config)
            rename=overlay/dnd_matrix.RENAME_DIRECTORY.lstrip('/')
            self.assertEqual({p.name:p.read_bytes() for p in rename.iterdir()},{'.anchor':b'anchor'})
            space_makes=[a for a in actions if any(
                e['type']=='key' and e['data']['down'] and e['data']['key']['data']=='spc'
                for e in a.get('arguments',{}).get('events',[])
            )]
            self.assertEqual(len(space_makes),2)

    def test_terminal_readiness_uses_command_not_readline_prefix(self):
        with tempfile.TemporaryDirectory() as folder:
            overlay=Path(folder)/'overlay';overlay.mkdir()
            env={'DUNIT_MATRIX_CASES':'gui_files->gui_terminal'}
            with patch.dict('os.environ',env,clear=True):markers=dnd_matrix.prepare(overlay)
            actions=json.loads(markers.read_text())['run']['command_actions']['exec /app/gui_server']
            command=next(a['type_text'] for a in actions if a.get('type_text','').startswith('echo m'))
            self.assertTrue(any(a.get('wait_marker')==command for a in actions))
            self.assertTrue(any(a.get('wait_marker','').startswith('[MATRIX] filesystem case ') for a in actions))

    def test_keyboard_edges_are_balanced_without_virtual_release_timers(self):
        with tempfile.TemporaryDirectory() as folder:
            overlay=Path(folder)/'overlay';overlay.mkdir()
            with patch.dict('os.environ',{},clear=True):markers=dnd_matrix.prepare(overlay)
            actions=json.loads(markers.read_text())['run']['command_actions']['exec /app/gui_server']
            held=set()
            for action in actions:
                self.assertNotEqual(action.get('execute'),'send-key')
                for event in action.get('arguments',{}).get('events',[]):
                    if event['type']!='key':continue
                    data=event['data'];key=data['key']['data']
                    if data['down']:
                        self.assertNotIn(key,held);held.add(key)
                    else:
                        self.assertIn(key,held);held.remove(key)
            self.assertFalse(held)

    def test_native_aliases_launch_production_binaries_and_require_every_marker(self):
        with tempfile.TemporaryDirectory() as folder:
            overlay=Path(folder)/'overlay';overlay.mkdir()
            with patch.dict('os.environ',{},clear=True):markers=dnd_matrix.prepare(overlay)
            data=dnd_matrix.load();required={entry['marker'] for entry in json.loads(markers.read_text())['required']}
            for cell in data['cells']:self.assertIn(f"[DND] {cell['source']}->{cell['target']} ok",required)
            for role in ('s','t'):
                for app in data['applications']:
                    path=overlay/'system/share/dunit/apps'/f'm77_{role}_{app}'/'dunit.toml'
                    parsed=parse_manifest(path.read_text(),path,[app],dnd_matrix.ROOT/'abi/rights.abi')
                    self.assertEqual(parsed.binary,app)


class MatrixDiagnosticsTests(unittest.TestCase):
    def test_opt_in_retains_pre_copy_files_frames_without_changing_gates(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            run = root / 'run'
            run.mkdir()
            capture = run / 'matrix-widget-diagnostics'
            settings = {'DUNIT_MATRIX_CASES': 'gui_terminal->gui_files'}
            for observed in (False, True):
                with tempfile.TemporaryDirectory(dir=root) as temp:
                    overlay = Path(temp) / 'overlay'
                    overlay.mkdir()
                    if observed:
                        settings['DUNIT_MATRIX_WIDGET_DIAGNOSTICS'] = '1'
                    with patch.dict('os.environ', settings, clear=True):
                        markers = json.loads(dnd_matrix.prepare(overlay, diagnostics_dir=capture).read_text())
                        if observed:
                            with self.assertRaises(FileExistsError):
                                dnd_matrix.prepare(overlay, diagnostics_dir=capture)
                        else:
                            normal = markers
                            self.assertFalse(capture.exists())
            self.assertTrue(capture.is_dir())
            for key in ('required', 'forbidden'):
                self.assertEqual(normal[key], markers[key])
            normal_actions = normal['run']['command_actions']['exec /app/gui_server']
            actions = markers['run']['command_actions']['exec /app/gui_server']
            self.assertEqual([a for a in actions if a.get('execute') != 'screendump'],
                             [a for a in normal_actions if a.get('execute') != 'screendump'])
            frames = [(i, Path(a['arguments']['filename'])) for i, a in enumerate(actions)
                      if a.get('execute') == 'screendump']
            self.assertTrue(all(path.parent == capture for _, path in frames))
            files = [(i, path.name) for i, path in frames if '-40-files-' in path.name]
            self.assertEqual([name for _, name in files],
                             [f'm77-matrix-40-files-{step}.ppm'
                              for step in ('menu', 'menu-choice', 'rename', 'before-copy')])
            def first_key(code):
                return next(i for i, a in enumerate(actions)
                            if any(e['type'] == 'key' and e['data']['down']
                                   and e['data']['key']['data'] == code
                                   for e in a.get('arguments', {}).get('events', [])))
            self.assertLess(files[1][0], first_key('spc'))
            self.assertLess(first_key('spc'), files[2][0])
            self.assertLess(first_key('a'), files[3][0])
            self.assertLess(files[3][0], first_key('c'))


class DragTraceTests(unittest.TestCase):
    def events(self, *body):
        return "\n".join((
            "[XFR] rx pid=204 kind=DragOffer transfer=0 captured=true",
            "[XFR] tx pid=204 kind=Result transfer=329 arg0=0",
            "[XFR] tx pid=205 kind=DragEnter transfer=329 arg0=0",
            *body,
        ))

    def test_wait_for_actual_target_acceptance_at_final_motion(self):
        motion = "[XFR] tx pid=205 kind=DragMotion transfer=329 arg0=280"
        accept = ("[XFR] rx pid=205 kind=DragAccept transfer=329 captured=false",
                  "[XFR] tx pid=205 kind=Result transfer=329 arg0=0",
                  "[XFR] tx pid=204 kind=DragAction transfer=329 arg0=0")
        reject = (*accept[:2], accept[2].replace("arg0=0", "arg0=4294967295"))
        self.assertFalse(ready_to_drop(self.events(motion, *reject), 280))
        self.assertTrue(ready_to_drop(self.events(motion, *reject, *accept), 280))
        self.assertFalse(ready_to_drop(self.events(motion, *accept, *reject), 280))
        self.assertFalse(ready_to_drop(self.events(motion, *accept), 279))
        self.assertFalse(ready_to_drop(self.events(motion, *accept,
            "[XFR] tx pid=205 kind=DragLeave transfer=329 arg0=0"), 280))
        self.assertFalse(ready_to_drop(self.events(motion, *reject,
            "[XFR] tx pid=204 kind=Cancelled transfer=329 arg0=5", *accept), 280))
        self.assertFalse(ready_to_drop(self.events(motion, *accept,
            "[XFR] tx pid=204 kind=DragDrop transfer=329 arg0=0"), 280))
        self.assertFalse(ready_to_drop(self.events(motion, *accept,
            "[XFR] tx pid=206 kind=DragEnter transfer=329 arg0=0"), 280))

    def test_positive_cases_wait_inside_gesture_and_keep_exact_readback(self):
        with tempfile.TemporaryDirectory() as folder:
            overlay=Path(folder)/"overlay";overlay.mkdir()
            env={"DUNIT_MATRIX_CASES":"gui_terminal->gui_settings,gui_editor->gui_image"}
            with patch.dict("os.environ",env,clear=True):
                markers=json.loads(dnd_matrix.prepare(overlay).read_text())
            actions=markers["run"]["command_actions"]["exec /app/gui_server"]
            waits=[(i,a) for i,a in enumerate(actions) if "wait_drag_ready" in a]
            self.assertEqual(len(waits),1)
            i,a=waits[0]
            self.assertEqual(a["wait_drag_ready"],{"case":42,"target_x":280})
            self.assertEqual(actions[i+2]["arguments"]["events"],
                             [{"type":"btn","data":{"down":False,"button":"left"}}])
            self.assertTrue(any(x.get("wait_marker")==" kind=Complete transfer=" for x in actions[i+3:]))
            self.assertTrue(any(x.get("wait_marker")=="[DND] gui_terminal->gui_settings ok" for x in actions[i+3:]))

    def test_reject_result_zero_and_late_stale_are_not_positive_acceptance(self):
        report = diagnose(self.events(
            "[XFR] rx pid=205 kind=DragAccept transfer=329 captured=false",
            "[XFR] tx pid=205 kind=Result transfer=329 arg0=0",
            "[XFR] tx pid=204 kind=DragAction transfer=329 arg0=4294967295",
            "[XFR] tx pid=205 kind=DragMotion transfer=329 arg0=95",
            "[XFR] tx pid=204 kind=Cancelled transfer=329 arg0=5",
            "[XFR] tx pid=205 kind=Cancelled transfer=329 arg0=5",
            "[XFR] rx pid=205 kind=DragAccept transfer=329 captured=false",
            "[XFR] tx pid=205 kind=Result transfer=329 arg0=3",
        ), 329, 204, 205)
        self.assertEqual([d['outcome'] for d in report['target_decisions']], ['reject', 'stale'])
        self.assertEqual([d['after_cancel'] for d in report['target_decisions']], [False, True])
        self.assertEqual([d['meaning'] for d in report['cancellations']], ['unsupported'] * 2)
        self.assertEqual(report['target_complete_lines'], [])

    def test_accept_requires_matching_peer_transfer_and_ordered_action(self):
        report = diagnose(self.events(
            "[XFR] rx pid=206 kind=DragAccept transfer=329 captured=false",
            "[XFR] tx pid=206 kind=Result transfer=329 arg0=0",
            "[XFR] tx pid=204 kind=DragAction transfer=329 arg0=1",
            "[XFR] rx pid=205 kind=DragAccept transfer=329 captured=false",
            "[XFR] tx pid=205 kind=Result transfer=329 arg0=0",
            "[XFR] tx pid=204 kind=DragAction transfer=1329 arg0=1",
            "[XFR] rx pid=205 kind=DragAccept transfer=329 captured=false",
            "[XFR] tx pid=205 kind=Result transfer=329 arg0=0",
            "ordinary text mentions [XFR] tx pid=204 kind=DragAction transfer=329 arg0=1",
            "[XFR] tx pid=204 kind=DragAction transfer=329 arg0=17",
            "[XFR] rx pid=205 kind=DragAccept transfer=329 captured=false",
            "[XFR] tx pid=205 kind=Result transfer=329 arg0=0",
            "[STDOUT] [XFR] tx pid=204 kind=DragAction transfer=329 arg0=0",
            "[XFR] tx pid=205 kind=DragDrop transfer=329 arg0=0",
            "[XFR] rx pid=205 kind=Complete transfer=329 captured=false",
            "[XFR] tx pid=205 kind=Result transfer=329 arg0=0",
        ), 329, 204, 205)
        self.assertEqual([d['outcome'] for d in report['target_decisions']],
                         ['unconfirmed', 'unconfirmed', 'accept'])
        self.assertEqual(report['target_decisions'][-1]['format_index'], 0)
        self.assertEqual(len(report['target_complete_lines']), 1)
        self.assertEqual(len(report['target_drop_lines']), 1)

    def test_truncated_trace_is_an_adjacency_barrier(self):
        report = diagnose(self.events(
            "[XFR] rx pid=205 kind=DragAccept transfer=329 captured=false",
            "[XFR] tx pid=205 kind=Result transfer=329 arg0=0",
            "[XFR] rx pid=205 kind=DragAccept transfer=329 capt",
            "[XFR] tx pid=204 kind=DragAction transfer=329 arg0=0",
            "[XFR] rx pid=205 kind=Complete transfer=329 captured=false",
            "[XFR] tx pid=205 kind=Result transfer=329 arg0=0",
        ), 329, 204, 205)
        self.assertEqual(report['target_decisions'][0]['outcome'], 'unconfirmed')
        self.assertEqual(report['target_complete_lines'], [])

    def test_no_positive_accept_after_leave_or_missing_source_offer(self):
        serial = self.events(
            "[XFR] tx pid=205 kind=DragLeave transfer=329 arg0=0",
            "[XFR] rx pid=205 kind=DragAccept transfer=329 captured=false",
            "[XFR] tx pid=205 kind=Result transfer=329 arg0=0",
            "[XFR] tx pid=204 kind=DragAction transfer=329 arg0=0",
        )
        self.assertEqual(diagnose(serial, 329, 204, 205)['target_decisions'][0]['outcome'],
                         'unconfirmed')
        with self.assertRaisesRegex(ValueError, 'unique captured source offer'):
            diagnose(serial.replace('captured=true', 'captured=false'), 329, 204, 205)
        with self.assertRaisesRegex(ValueError, 'unique captured source offer'):
            diagnose(serial + "\n" + serial, 329, 204, 205)
        with self.assertRaisesRegex(ValueError, 'two distinct'):
            diagnose(serial, 329, 204, 204)


if __name__ == '__main__':
    unittest.main()
