#!/usr/bin/env python3
"""Composer boundary tests; actual full archive/runtime proof uses native fixtures."""
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import tomllib

from build_rolling_system_payload import (
    DWM_CONFIG, DWM_MARKER, LIVE_ONLY, SYSTEM_PROGRAMS, compose_full_dwm,
    compose_minimal, read_regular, write_payload, _without_welcome,
)
from installed_system import InstalledSystem
from pack_initrd import pack

CONFIG = b"""[application.gui_terminal]
name = "Terminal"
[application.gui_welcome]
name = "Welcome"
exec = "/system/libexec/gui_welcome"
[launcher]
entries = ["gui_terminal"]
"""

def fixture():
    # The profile verifier is separately tested with exact real ELFs/archives.
    # These bytes exercise only the deterministic projection and authority fence.
    entries = {p: b"live" for p in LIVE_ONLY}
    entries.update({p: b"program" for p in SYSTEM_PROGRAMS})
    entries.update({p: CONFIG for p in DWM_CONFIG})
    entries.update({"/app/gui_terminal": b"terminal", "/app/gui_server": b"compositor",
                    "/app/pbc": b"discovery", "/system/lib/ld-musl-x86_64.so.1": b"loader",
                    "/assets/themes/original": b"unchanged"})
    base = InstalledSystem(("/persist", "/tmp", "/system/lib"),
        {"/system/bin/init": b"sealed init", "/system/libexec/netd": b"sealed netd",
         "/system/bin/pbc": b"private worker", "/system/share/network/defaults.toml": b"sealed defaults",
         "/system/boot-services/netd.toml": b"sealed service"},
        frozenset({"/system/bin/init", "/system/bin/pbc", "/system/libexec/netd"}),
        ("/users", "/var/pbc", "/var/pbc-inbox"), b"rescue")
    return base, entries

def archive(entries):
    return pack(sorted(entries.items()))

class RollingPayloadTests(unittest.TestCase):
    def test_exact_projection_preserves_every_nonlive_asset(self):
        base, stock = fixture()
        with patch("build_rolling_system_payload.verify_entries") as verify:
            result = compose_full_dwm(base, archive(stock))
        verify.assert_called_once_with(stock, "dwm")
        expected = set(stock) - LIVE_ONLY | set(base.system_files) | {"/system/bin/gui_server", DWM_MARKER}
        self.assertEqual(set(result.system_files), expected)
        for path, data in stock.items():
            if path not in LIVE_ONLY and path not in DWM_CONFIG:
                self.assertEqual(result.system_files[path], data)
        for path, data in base.system_files.items():
            self.assertEqual(result.system_files[path], data)
        self.assertEqual(result.system_files["/system/bin/gui_server"], stock["/app/gui_server"])
        self.assertEqual(result.system_files[DWM_MARKER], b"DUNIT-DWM-V1\n")
        self.assertEqual(result.data_directories, base.data_directories)
        self.assertEqual(result.rescue_archive, base.rescue_archive)
        self.assertNotIn("gui_welcome", tomllib.loads(result.system_files[DWM_CONFIG[0]].decode())["application"])

    def test_refuses_missing_or_extra_authority_and_overlap(self):
        for kind in ("missing", "extra", "overlap", "equal", "marker", "alias"):
            base, stock = fixture()
            if kind == "missing": del stock["/app/setup"]
            elif kind == "extra": stock["/system/libexec/evil"] = b"untrusted"
            elif kind == "overlap": stock["/system/bin/init"] = b"untrusted"
            elif kind == "equal": stock["/app/pbc"] = base.system_files["/system/bin/pbc"]
            elif kind == "marker": stock[DWM_MARKER] = b"DUNIT-DWM-V1\n"
            else: stock[DWM_CONFIG[0]] += b"#different"
            with self.subTest(kind=kind), patch("build_rolling_system_payload.verify_entries"):
                with self.assertRaises(ValueError):
                    compose_full_dwm(base, archive(stock))

    def test_welcome_removal_does_not_change_config_semantics(self):
        parsed = tomllib.loads(CONFIG.decode())
        del parsed["application"]["gui_welcome"]
        self.assertEqual(tomllib.loads(_without_welcome(CONFIG).decode()), parsed)
        for bad in (CONFIG.replace(b'"/system/libexec/gui_welcome"', b'"/app/evil"'),
                    CONFIG.replace(b'["gui_terminal"]', b'["gui_welcome"]'),
                    CONFIG.replace(b"[application.gui_welcome]", b"[application.other]")):
            with self.assertRaises(ValueError):
                _without_welcome(bad)

    def test_minimal_worker_and_discovery_are_distinct(self):
        base, _ = fixture()
        with patch("build_rolling_system_payload._read_program", return_value=b"discovery"):
            result = compose_minimal(Path("."), base)
        self.assertEqual(result.system_files["/app/pbc"], b"discovery")
        self.assertEqual(result.system_files["/system/bin/pbc"], b"private worker")
        with patch("build_rolling_system_payload._read_program", return_value=b"private worker"):
            with self.assertRaises(ValueError):
                compose_minimal(Path("."), base)

    def test_regular_input_bound_fifo_and_symlink(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            good = root/"good";good.write_bytes(b"abc")
            self.assertEqual(read_regular(good, 3), b"abc")
            link = root/"link";link.symlink_to(good)
            fifo = root/"fifo";os.mkfifo(fifo)
            for path, limit in ((good,2),(link,3),(fifo,3),(root/"missing",3)):
                with self.subTest(path=path.name), self.assertRaises(ValueError):
                    read_regular(path,limit)

    def test_wrong_archive_pin_or_existing_output_before_format(self):
        base, _ = fixture()
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder);src=root/"archive";src.write_bytes(b"wrong")
            existing=root/"existing";existing.mkdir()
            with patch("build_rolling_system_payload.load_installed_system", return_value=base), \
                 patch("build_rolling_system_payload.format_dunitfs") as formatter:
                with self.assertRaisesRegex(ValueError, "fresh output"):
                    write_payload(root,existing,"dwm","1"*40,src,"2"*64)
                out=root/"new"
                with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
                    write_payload(root,out,"dwm","1"*40,src,"2"*64)
                self.assertFalse(out.exists())
                formatter.assert_not_called()

if __name__ == "__main__":
    unittest.main()
