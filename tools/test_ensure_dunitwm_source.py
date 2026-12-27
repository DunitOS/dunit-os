#!/usr/bin/env python3
from pathlib import Path
import os
import subprocess
import tempfile
import unittest
from ensure_dunitwm_source import ensure, WM


def run(root, *args):
    return subprocess.check_output(['git', '-C', str(root), *args], stderr=subprocess.STDOUT, text=True).strip()


class DunitWMSource(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name) / 'os'
        self.vendor = Path(self.temp.name) / 'wm'
        # Local test fixture only, no network fetch.
        old = os.environ.get('GIT_ALLOW_PROTOCOL')
        os.environ['GIT_ALLOW_PROTOCOL'] = 'file'
        self.addCleanup(lambda: os.environ.pop('GIT_ALLOW_PROTOCOL', None) if old is None else os.environ.__setitem__('GIT_ALLOW_PROTOCOL', old))
        for repo in [self.root, self.vendor]:
            repo.mkdir()
            run(repo, 'init', '-q')
            run(repo, 'config', 'user.name', 'Fixture')
            run(repo, 'config', 'user.email', 'fixture@example.invalid')
        manifest = self.vendor / 'Cargo.toml'
        manifest.write_text('[package]\nname="wm"\nversion="1.0.0"\n')
        run(self.vendor, 'add', '.'); run(self.vendor, 'commit', '-qm', 'one')
        self.old = run(self.vendor, 'rev-parse', 'HEAD')
        run(self.root, 'submodule', 'add', str(self.vendor), str(WM))
        run(self.root, 'commit', '-qam', 'old pin')
        manifest.write_text('[package]\nname="wm"\nversion="2.0.0"\n')
        run(self.vendor, 'commit', '-qam', 'two')
        self.new = run(self.vendor, 'rev-parse', 'HEAD')
        run(self.root, 'update-index', '--cacheinfo', f'160000,{self.new},{WM}')

    def test_stale_clean_checkout_updates_and_repeated_build_is_offline(self):
        ensure(self.root)
        self.assertEqual(run(self.root / WM, 'rev-parse', 'HEAD'), self.new)
        ensure(self.root)

    def test_stale_dirty_checkout_is_not_overwritten(self):
        file = self.root / WM / 'Cargo.toml'
        file.write_text('local edit')
        with self.assertRaisesRegex(RuntimeError, 'has local changes'):
            ensure(self.root)
        self.assertEqual(file.read_text(), 'local edit')
        self.assertEqual(run(self.root / WM, 'rev-parse', 'HEAD'), self.old)

    def test_updated_dirty_checkout_remains_available_for_development(self):
        ensure(self.root)
        file = self.root / WM / 'Cargo.toml'
        file.write_text('local edit')
        ensure(self.root)
        self.assertEqual(file.read_text(), 'local edit')

    def test_export_with_bundled_sources_is_supported(self):
        path = Path(self.temp.name) / 'export'
        (path / WM).mkdir(parents=True)
        (path / WM / 'Cargo.toml').write_text('fixture')
        ensure(path)


if __name__ == '__main__':
    unittest.main()
