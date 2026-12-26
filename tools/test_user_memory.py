#!/usr/bin/env python3
"""Actual user access/copy scopes with owned host mappings and privileged shims."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from dunit_cli import ROOT

class UserMemory(unittest.TestCase):
    def compile(self,negative=''):
        source=(ROOT/'tools/test_user_memory_host.rs.in').read_text()
        for name,path in [('ARCH','kernel/src/arch/mod.rs'),('SYNC','kernel/src/sync.rs'),('MEMORY','kernel/src/syscall/user_memory.rs'),('USER_VM','kernel/src/memory/user_vm.rs')]:
            source=source.replace('@'+name+'@',json.dumps(str(ROOT/path)))
        syscall = (ROOT / 'kernel/src/syscall/mod.rs').read_text()
        caps = (ROOT / 'kernel/src/syscall/file_cap.rs').read_text()
        entry_start = syscall.index('pub struct UserDirEntry {')
        entry_end = syscall.index('\n}', entry_start) + 2
        limit = next(line for line in syscall.splitlines() if line.startswith('const MAX_USER_DIRENTS:'))
        # Use the exact common native file-type encoder after its extraction
        # from the x86 syscall module, then the actual directory copy handlers.
        file_meta = (ROOT / 'kernel/src/native_file_meta.rs').read_text()
        file_type = file_meta[file_meta.index('pub(crate) fn user_file_type('):file_meta.index('pub(crate) fn file_stat_bytes(')]
        common = 'use crate::fs::vfs::FileType;\n' + file_type + syscall[syscall.index('fn user_direntry_bytes('):syscall.index('fn sys_stat(')]
        capability = caps[caps.index('fn readdir('):caps.index('fn child(')]
        source = source.replace('@DIRENT@', '#[repr(C)]\n' + syscall[entry_start:entry_end])
        source = source.replace('@DIRECTORIES@', limit + '\n' + common + '\n' + capability)
        source=source.replace('@NEGATIVE@',negative)
        with tempfile.TemporaryDirectory() as folder:
            path=Path(folder)/'memory.rs';path.write_text(source)
            result=subprocess.run([os.environ.get('RUSTC','rustc'),'--edition=2021',str(path),'-O','-o',str(path.with_suffix(''))],capture_output=True,text=True)
            if not negative and result.returncode==0:subprocess.run([str(path.with_suffix(''))],check=True,timeout=30)
            return result
    def test_actual_mapping_pin_permissions_and_copies(self):
        result=self.compile();self.assertEqual(result.returncode,0,result.stderr)
    def test_borrowed_user_view_cannot_escape(self):
        result=self.compile('let _=with_mapping(ptr as u64,4,false,|mapping|Ok(mapping));');self.assertNotEqual(result.returncode,0);self.assertIn('lifetime',result.stderr)
    def test_user_view_cannot_migrate(self):
        result=self.compile('let _=with_mapping(ptr as u64,4,false,|mapping| {std::thread::spawn(move||mapping.copy_into(&mut [0;4]));Ok(())});');self.assertNotEqual(result.returncode,0);self.assertIn('cannot be sent between threads',result.stderr)
if __name__=='__main__':unittest.main()
