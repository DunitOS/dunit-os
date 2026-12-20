#!/usr/bin/env python3
"""Exercise the actual C archive packaging/linking commands on a host fixture."""
import contextlib
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import ensure_c_ui

class Archive(unittest.TestCase):
    def test_export_root_and_real_undefined_libc_symbol_survive_packaging(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder);source=root/'runtime.c';obj=root/'runtime.o';raw=root/'raw.a'
            # This is a packaging fixture, not a substitute UI implementation.
            source.write_text('#include <stdio.h>\nint dunit_ui_pointer_mode_v1(void){return 47;}\nint unused(void){return 99;}\nint dunit_ui_choose_file_v1(void){return 43;}\nint dunit_ui_run_extended_v1(void){return 37;}\nint dunit_transfer_request_v1(void){return 41;}\nint dunit_ui_run_v1(void){puts("archive callable");return 17;}\nint dunit_ui_run_styled_v1(void){puts("styled archive callable");return 23;}\nint dunit_ui_run_text_v1(void){puts("text archive callable");return 29;}\nint dunit_ui_run_app_v1(void){puts("app archive callable");return 31;}\n')
            subprocess.run(['cc','-ffunction-sections','-fdata-sections','-c',str(source),'-o',str(obj)],check=True)
            subprocess.run(['ar','rcs',str(raw),str(obj)],check=True)
            compiler=root/'cargo';compiler.write_text('#!/usr/bin/env python3\nprint('+repr(json.dumps({'reason':'compiler-artifact','target':{'name':'dunit_c'},'filenames':[str(raw)]}))+')\n');compiler.chmod(0o755)
            checkout=root/'clean-checkout'
            runtime=checkout/'runtime/dunit-c'
            runtime.mkdir(parents=True)
            for name in ('api.json','staticlib.ld'):
                (runtime/name).write_bytes((ensure_c_ui.ROOT/'runtime/dunit-c'/name).read_bytes())
            build=checkout/'build'
            self.assertFalse(build.exists())
            sysroot=root/'sysroot'
            def install():
                with (patch.object(ensure_c_ui,'ROOT',checkout),
                      patch.object(ensure_c_ui,'cargo',return_value=str(compiler)),
                      contextlib.redirect_stdout(io.StringIO())):
                    ensure_c_ui.install(sysroot)
            install()
            self.assertEqual(list(build.iterdir()),[])
            archive=sysroot/'lib/libdunit_ui.a'
            symbols=subprocess.check_output(['nm','-g','--defined-only',str(archive)],text=True)
            self.assertIn(' dunit_ui_run_v1',symbols);self.assertNotIn(' unused',symbols)
            self.assertIn(' dunit_ui_run_styled_v1',symbols)
            self.assertIn(' dunit_ui_run_text_v1',symbols)
            self.assertIn(' dunit_ui_run_app_v1',symbols)
            self.assertIn(' dunit_ui_run_extended_v1',symbols)
            self.assertIn(' dunit_transfer_request_v1',symbols)
            self.assertIn(' dunit_ui_choose_file_v1',symbols)
            self.assertIn(' dunit_ui_pointer_mode_v1',symbols)
            unresolved=subprocess.check_output(['nm','-u',str(archive)],text=True)
            self.assertIn(' puts',unresolved)
            client=root/'client.c';exe=root/'client'
            client.write_text('extern int dunit_ui_choose_file_v1(void); extern int dunit_ui_run_extended_v1(void); extern int dunit_transfer_request_v1(void); extern int dunit_ui_run_v1(void); extern int dunit_ui_run_styled_v1(void); extern int dunit_ui_run_text_v1(void); extern int dunit_ui_run_app_v1(void); int main(void){return dunit_ui_choose_file_v1()!=43 || dunit_ui_run_extended_v1()!=37 || dunit_transfer_request_v1()!=41 || dunit_ui_run_v1()!=17 || dunit_ui_run_styled_v1()!=23 || dunit_ui_run_text_v1()!=29 || dunit_ui_run_app_v1()!=31;}\n')
            subprocess.run(['cc',str(client),str(archive),'-o',str(exe)],check=True)
            result=subprocess.run([str(exe)],capture_output=True,text=True)
            self.assertEqual(result.returncode,0);self.assertEqual(result.stdout,'archive callable\nstyled archive callable\ntext archive callable\napp archive callable\n')

            # Seed a different, valid archive so the next run really replaces
            # it. A failure during the copy must only touch private staging.
            previous=raw.read_bytes()
            archive.write_bytes(previous)
            def broken_copy(_, destination):
                Path(destination).write_bytes(b'incomplete')
                raise OSError('fixture copy interrupted')
            with patch.object(ensure_c_ui.shutil,'copy2',side_effect=broken_copy):
                with self.assertRaisesRegex(OSError,'fixture copy interrupted'):
                    install()
            self.assertEqual(archive.read_bytes(),previous)
            self.assertEqual(list(archive.parent.iterdir()),[archive])
            self.assertEqual(list(build.iterdir()),[])
if __name__=='__main__':unittest.main()
