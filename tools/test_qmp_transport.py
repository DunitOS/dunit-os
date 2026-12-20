"""Exercise QMP stdio framing, partial I/O, errors, EOF and bounded timeouts."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest

from qemu_test import Qmp, build_qemu_command, write_error_config


PEER = r'''
import json, os, sys
def emit(value):
    data=(json.dumps(value)+'\n').encode()
    os.write(1,data[:3]);sys.stdout.buffer.write(data[3:]);sys.stdout.buffer.flush()
emit({'QMP':{'version':{}}})
for line in sys.stdin:
    message=json.loads(line)
    command=message['execute']
    if command=='quit':
        emit({'return':{}});break
    if command=='bad':
        emit({'error':{'class':'CommandNotFound'}});continue
    if command=='shutdown':
        emit({'event':'SHUTDOWN','data':message['arguments']})
    if command=='shutdown-after-reply':
        emit({'return':{}})
        emit({'event':'SHUTDOWN','data':message['arguments']})
        break
    if command=='close-after-reply':
        emit({'return':{}})
        break
    if command=='screendump':
        filename=message['arguments']['filename']
        if filename.endswith('rejected.ppm'):
            emit({'error':{'class':'GenericError','desc':'capture rejected'}});continue
        if not filename.endswith('missing.ppm'):
            with open(filename,'wb') as image:
                image.write(b'P6\n1 1\n255\n\x00\x00\x00')
    emit({'event':'TEST'})
    emit({'return':message.get('arguments',{})})
'''


class StdioTests(unittest.TestCase):
    def peer(self, code=PEER):
        process = subprocess.Popen([sys.executable, '-u', '-c', code],
                                   stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0)
        self.addCleanup(self.stop, process)
        qmp = Qmp(Path('unused.sock'), reader=process.stdout, writer=process.stdin)
        self.addCleanup(qmp.close)
        return qmp

    @staticmethod
    def stop(process):
        if process.poll() is None:
            process.kill()
        process.wait(timeout=5)

    def test_fragmented_greeting_events_large_payload_and_error(self):
        qmp = self.peer()
        qmp.connect(timeout=2)
        payload = {'text': 'тест' * 20000}
        self.assertEqual(qmp.execute('echo', payload, timeout=2), {'return': payload})
        self.assertEqual(qmp.execute('bad'), {'error': {'class': 'CommandNotFound'}})
        qmp.quit()

    def test_closed_peer_is_reported(self):
        qmp = self.peer('pass')
        with self.assertRaisesRegex(RuntimeError, 'transport closed'):
            qmp.connect(timeout=2)

    def test_screendump_creates_parent_and_requires_an_image(self):
        qmp = self.peer()
        qmp.connect(timeout=2)
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'nested' / 'capture.ppm'
            qmp.screendump(path)
            self.assertTrue(path.read_bytes().startswith(b'P6\n1 1\n'))
            with self.assertRaisesRegex(RuntimeError, 'capture rejected'):
                qmp.screendump(path.with_name('rejected.ppm'))
            with self.assertRaisesRegex(RuntimeError, 'produced no image'):
                qmp.screendump(path.with_name('missing.ppm'))
            old = path.with_name('missing.ppm')
            old.write_bytes(path.read_bytes())
            with self.assertRaisesRegex(RuntimeError, 'produced no image'):
                qmp.screendump(old)
            self.assertEqual(old.read_bytes(), path.read_bytes())

    def test_silent_peer_has_a_deadline(self):
        qmp = self.peer('import time; time.sleep(10)')
        started = time.monotonic()
        with self.assertRaises(TimeoutError):
            qmp.connect(timeout=0.05)
        self.assertLess(time.monotonic() - started, 1)

    def test_async_events_do_not_extend_response_deadline(self):
        qmp = self.peer(PEER.replace("emit({'return':message.get('arguments',{})})", "\n    if command=='flood':\n        while True: emit({'event':'BUSY'})\n    emit({'return':message.get('arguments',{})})"))
        qmp.connect(timeout=2)
        started = time.monotonic()
        with self.assertRaises(TimeoutError):
            qmp.execute('flood', timeout=0.05)
        self.assertLess(time.monotonic() - started, 1)

    def test_guest_shutdown_survives_command_response(self):
        qmp = self.peer()
        qmp.connect(timeout=2)
        qmp.execute('shutdown', {'guest': True, 'reason': 'guest-reset'})
        qmp.wait_for_guest_shutdown('guest-reset', timeout=0)

    def test_host_shutdown_cannot_satisfy_the_guest_contract(self):
        qmp = self.peer()
        qmp.connect(timeout=2)
        qmp.execute('shutdown', {'guest': False, 'reason': 'host-qmp-quit'})
        with self.assertRaisesRegex(RuntimeError, 'host-qmp-quit'):
            qmp.wait_for_guest_shutdown('guest-reset', timeout=1)

    def test_guest_shutdown_after_the_command_reply_is_received(self):
        qmp = self.peer()
        qmp.connect(timeout=2)
        data = {'guest': True, 'reason': 'guest-reset'}
        self.assertEqual(qmp.execute('shutdown-after-reply', data), {'return': {}})
        qmp.wait_for_guest_shutdown('guest-reset', timeout=1)

    def test_host_reset_requires_its_real_reason_and_non_guest_origin(self):
        expected = 'host-qmp-system-reset'
        correct = self.peer()
        correct.connect(timeout=2)
        self.assertEqual(correct.execute('shutdown-after-reply', {'guest': False, 'reason': expected}),
                         {'return': {}})
        correct.wait_for_shutdown(expected, timeout=1, guest=False)
        for data in ({'guest': True, 'reason': expected}, {'guest': False, 'reason': 'host-qmp-quit'}):
            with self.subTest(data=data):
                wrong = self.peer()
                wrong.connect(timeout=2)
                wrong.execute('shutdown-after-reply', data)
                with self.assertRaisesRegex(RuntimeError, 'expected host shutdown'):
                    wrong.wait_for_shutdown(expected, timeout=1, guest=False)

    def test_guest_shutdown_reason_must_match(self):
        qmp = self.peer()
        qmp.connect(timeout=2)
        qmp.execute('shutdown-after-reply', {'guest': True, 'reason': 'guest-shutdown'})
        with self.assertRaisesRegex(RuntimeError, 'guest-shutdown'):
            qmp.wait_for_guest_shutdown('guest-reset', timeout=1)

    def test_connection_close_without_shutdown_event_fails(self):
        qmp = self.peer()
        qmp.connect(timeout=2)
        self.assertEqual(qmp.execute('close-after-reply'), {'return': {}})
        with self.assertRaisesRegex(RuntimeError, 'transport closed'):
            qmp.wait_for_guest_shutdown('guest-reset', timeout=1)

    def test_command_preserves_unix_default_and_supports_stdio(self):
        args = (Path('test.iso'), False, 'tcg', '512M', Path('test.sock'), Path('serial.log'), [])
        default = build_qemu_command(*args)
        stdio = build_qemu_command(*args, qmp_transport='stdio')
        self.assertEqual(default[default.index('-qmp') + 1], 'unix:test.sock,server,nowait')
        self.assertEqual(stdio[stdio.index('-qmp') + 1], 'stdio')


class WriteFaultTests(unittest.TestCase):
    def test_scoped_one_shot_rule_and_out_of_bounds_images(self):
        with tempfile.TemporaryDirectory() as temporary:
            folder = Path(temporary)
            image = folder / 'image,with:punctuation.img'
            image.write_bytes(bytes(1024))
            config = write_error_config(image, folder, 1)
            self.assertEqual(config.parent, folder)
            self.assertEqual(config.read_text(encoding='ascii'),
                             '[inject-error]\nevent = "write_aio"\niotype = "write"\n'
                             'sector = "1"\nerrno = "5"\nonce = "on"\n')
            self.assertNotEqual(config, write_error_config(image, folder, 1))
            for sector in (-1, 2):
                with self.assertRaisesRegex(ValueError, 'outside the image'):
                    write_error_config(image, folder, sector)
            alias = folder / 'link.img'
            alias.symlink_to(image)
            for invalid in (folder, alias):
                with self.assertRaisesRegex(ValueError, 'requires a regular image'):
                    write_error_config(invalid, folder, 0)

    def test_exactly_one_filtered_disk_and_default_is_unchanged(self):
        args = (Path('old,:test.img'), True, 'tcg', '512M', Path('test.sock'), Path('serial.log'), [])
        for bus, expected_bus in (('ahci', 'ide-hd,bus=ide.0'),
                                  ('virtio', 'virtio-blk-pci,disable-modern=on,disable-legacy=off')):
            with self.subTest(bus=bus):
                default = build_qemu_command(*args, disk_bus=bus)
                self.assertIn('-drive', default)
                self.assertNotIn('-blockdev', default)
                fault = build_qemu_command(*args, disk_bus=bus, write_fault=Path('fault,:test.conf'))
                self.assertNotIn('-drive', fault)
                self.assertEqual(fault.count('-blockdev'), 1)
                self.assertEqual(fault.count('-device'), 1)
                graph = json.loads(fault[fault.index('-blockdev') + 1])
                self.assertEqual(graph['node-name'], 'dunit-fault')
                self.assertEqual(graph['file']['driver'], 'blkdebug')
                self.assertEqual(graph['file']['config'], 'fault,:test.conf')
                self.assertEqual(graph['file']['image']['filename'], str(args[0].resolve()))
                device = fault[fault.index('-device') + 1]
                self.assertEqual(device, f'{expected_bus},drive=dunit-fault,bootindex=1,werror=report')


if __name__ == '__main__':
    unittest.main()
