#!/usr/bin/env python3
"""Add file/null child stdio using only the verified native descriptor ABI."""
import argparse, hashlib
from pathlib import Path
p=argparse.ArgumentParser(description=__doc__)
p.add_argument("--private",required=True,type=Path)
a=p.parse_args()
root=a.private.resolve()/"sysroot/lib/rustlib/src/rust/library/std/src/sys"
proc=root/"process/dunit.rs"; fs=root/"fs/dunit.rs"
pins={proc:"c8c430e3ef729463f4657dcda29646903449e90acbee18de1461667b401125c0",fs:"c8625c3d7540a3db8ea03a6d798567da4ba3c6bdf6e3bcf86b70d20152d5c341",root/"process/dunit_exec_path.rs":"bf0abbae44e5fad6ff03e3462ca7c4225c41691df7c475834a006d8b1ed5c76c"}
for path,pin in pins.items():
    if hashlib.sha256(path.read_bytes()).hexdigest()!=pin:raise SystemExit(f"previous stage differs: {path}")
def replace(s,old,new):
    if s.count(old)!=1:raise SystemExit(f"unexpected source shape: {old}")
    return s.replace(old,new)
f=replace(fs.read_text(),'    pub fn duplicate(&self)->io::Result<File>{fd(unsafe{fcntl(self.0,F_DUPFD_CLOEXEC,0i64)})}',"""    fn duplicate_min(&self,min:i64)->io::Result<File>{
        let copy=fd(unsafe{fcntl(self.0,F_DUPFD_CLOEXEC,min)})?;
        if i64::from(copy.0)<min{rtabort!("Dunit F_DUPFD_CLOEXEC returned low fd")}
        Ok(copy)
    }
    pub fn duplicate(&self)->io::Result<File>{self.duplicate_min(0)}
    pub(crate) fn duplicate_for_spawn(&self)->io::Result<File>{self.duplicate_min(3)}
    pub(crate) fn raw_fd(&self)->i32{self.0}""")
s=proc.read_text()
s=replace(s,'    #[allow(dead_code)] // This variant exists only for the Debug impl\n    InheritFile(File),','    InheritFile(File),')
s=replace(s,'    fn posix_spawn_file_actions_adddup2(fa:*mut SpawnActionsRaw,source:c_int,target:c_int)->c_int;',"""    fn posix_spawn_file_actions_adddup2(fa:*mut SpawnActionsRaw,source:c_int,target:c_int)->c_int;
    fn posix_spawn_file_actions_addopen(fa:*mut SpawnActionsRaw,target:c_int,path:*const c_char,flags:c_int,mode:core::ffi::c_uint)->c_int;""")
s=replace(s,'    fn chdir(&mut self,p:&Path)->io::Result<()>{',"""    fn open_null(&mut self,target:i32)->io::Result<()>{
        // Only this non-mutating device is opened by child actions, so failed
        // PATH attempts do not create or truncate any files.
        let flags=if target==0{0}else{1}; // O_RDONLY / O_WRONLY
        pstatus(unsafe{posix_spawn_file_actions_addopen(self.0.as_mut_ptr(),target,c"/dev/null".as_ptr(),flags,0)})
    }
    fn chdir(&mut self,p:&Path)->io::Result<()>{""")
start=s.index("fn wire(");end=s.index("\n#[repr(C)]\nstruct PollFd",start)
s=s[:start]+Path(__file__).with_name("wire.rs").read_text()+s[end:]
proc.write_text(s);fs.write_text(f)
