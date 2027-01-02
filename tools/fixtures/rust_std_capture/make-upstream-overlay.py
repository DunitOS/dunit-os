#!/usr/bin/env python3
"""Stage 10: actual native pipes and bounded capture on explicit Dunit target."""
import argparse,hashlib
from pathlib import Path
HERE=Path(__file__).resolve().parent
STD=Path("library/std/src")
UPSTREAM={"sys/pipe/mod.rs":"613fc85805097e868c11fb255f5bafd9284856def75f1b0831100c6c44639d0c",
"sys/pipe/unsupported.rs":"47e819502ea07b6674e7f7e247e4b568cef6d5d699fbcf575a50b0e2584d621a",
"process.rs":"fd85f17cdcdc8d70ffca25c0347d3d97754b1a1c85f1cf993db80652eb96fcb3",
"io/pipe.rs":"52d48abfdad39fb6234ff28f1f5a1fc9a9b55b7490d9a34b502a7e095f99b135"}
STAGE9={"sys/process/mod.rs":"f7845e34a4ff09644d12c55d2023dc7469defbf2e5bd448a8ded6125d7ec729c",
"sys/process/dunit.rs":"a5b3dfa99147eababa4cdc1bf7086c7814d28b12b49efc8bf19fbda550366692"}
def check(p,pin):
    b=p.read_bytes()
    if hashlib.sha256(b).hexdigest()!=pin:raise ValueError("pinned input differs: "+str(p))
    return b.decode()
def once(s,old,new):
    if s.count(old)!=1:raise ValueError("pinned shape differs: "+old)
    return s.replace(old,new)
def fragment(n):return (HERE/"upstream"/n).read_text()
p=argparse.ArgumentParser(description=__doc__);p.add_argument("--rust-src",required=True,type=Path);p.add_argument("--stage9-overlay",required=True,type=Path);p.add_argument("--output",required=True,type=Path);a=p.parse_args()
raw={n:check(a.rust_src/STD/n,pin) for n,pin in UPSTREAM.items()}
old={n:check(a.stage9_overlay/STD/n,pin) for n,pin in STAGE9.items()}
pipe_mod=once(raw["sys/pipe/mod.rs"],"cfg_select! {\n",'cfg_select! {\n    target_os = "dunit" => {\n        mod dunit;\n        pub use dunit::{Pipe, pipe};\n    }\n')
pipe_mod+='\n#[cfg(target_os = "dunit")]\npub(crate) use dunit::O_NONBLOCK;\n'
proc_mod=once(old["sys/process/mod.rs"],"    getpid, read_output,","    getpid,")
proc_mod+='\n#[cfg(not(target_os = "dunit"))]\npub use imp::read_output;\n#[cfg(target_os = "dunit")]\npub(crate) use dunit::drain_output;\n'
proc=old["sys/process/dunit.rs"]
proc=once(proc,"use crate::sys::{pal::dunit_abi as native,path::with_dunit_path};","use crate::sys::{pal::dunit_abi as native,path::with_dunit_path};\nuse crate::sys::pipe::{self,O_NONBLOCK};")
proc=once(proc,"    MakePipe,\n","    MakePipe,\n    ExistingPipe(ChildPipe),\n")
proc=once(proc,'''        if !matches!(&default,Stdio::Inherit)||!needs_stdin||
            [&self.stdin,&self.stdout,&self.stderr].iter().any(|s|!matches!(s,None|Some(Stdio::Inherit))){
            return unsupported()
        }
''','')
proc=once(proc,'''        let mut actions=if let Some(cwd)=&self.cwd{
            let mut a=Actions::new()?;a.chdir(Path::new(cwd))?;Some(a)
        }else{None};
        let fa=actions.as_mut().map_or(ptr::null(),|a|a.0.as_mut_ptr().cast_const());
        let mut pid=-1;
        pstatus(unsafe{posix_spawn(&mut pid,argv[0].as_ptr(),fa,ptr::null(),ap.as_ptr(),ep.as_ptr())})?;
        if pid<=0{rtabort!("Dunit spawn returned invalid PID")}
        Ok((Process{pid,status:None},StdioPipes{stdin:None,stdout:None,stderr:None}))
''','''        let mut actions=Actions::new()?;
        if let Some(cwd)=&self.cwd{actions.chdir(Path::new(cwd))?;}
        let(stdin,child_in)=wire(&mut actions,self.stdin.as_ref(),&default,0,needs_stdin)?;
        let(stdout,child_out)=wire(&mut actions,self.stdout.as_ref(),&default,1,needs_stdin)?;
        let(stderr,child_err)=wire(&mut actions,self.stderr.as_ref(),&default,2,needs_stdin)?;
        let mut pid=-1;
        pstatus(unsafe{posix_spawn(&mut pid,argv[0].as_ptr(),actions.0.as_ptr(),ptr::null(),ap.as_ptr(),ep.as_ptr())})?;
        if pid<=0{rtabort!("Dunit spawn returned invalid PID")}
        drop((child_in,child_out,child_err));
        Ok((Process{pid,status:None},StdioPipes{stdin,stdout,stderr}))
''')
proc=once(proc,'''pub fn output(_cmd: &mut Command) -> io::Result<(ExitStatus, Vec<u8>, Vec<u8>)> {
    unsupported()
}''','''pub fn output(cmd:&mut Command)->io::Result<(ExitStatus,Vec<u8>,Vec<u8>)>{
    let(mut p,mut pipes)=cmd.spawn(Stdio::MakePipe,false)?;
    drop(pipes.stdin.take());
    let(mut stdout,mut stderr)=(Vec::new(),Vec::new());
    let drained=drain_output(pipes.stdout.take(),&mut stdout,pipes.stderr.take(),&mut stderr);
    let status=p.wait()?;drained?;Ok((status,stdout,stderr))
}''')
proc=once(proc,"        pipe.diverge()","        Stdio::ExistingPipe(pipe)")
proc=once(proc,'''pub fn read_output(
    out: ChildPipe,
    _stdout: &mut Vec<u8>,
    _err: ChildPipe,
    _stderr: &mut Vec<u8>,
) -> io::Result<()> {
    match out.diverge() {}
}

''','')
proc=once(proc,"    fn posix_spawn_file_actions_addchdir_np(fa:*mut SpawnActionsRaw,path:*const c_char)->c_int;","    fn posix_spawn_file_actions_addchdir_np(fa:*mut SpawnActionsRaw,path:*const c_char)->c_int;\n    fn posix_spawn_file_actions_adddup2(fa:*mut SpawnActionsRaw,source:c_int,target:c_int)->c_int;")
proc=once(proc,"    fn chdir(&mut self,p:&Path)->io::Result<()>{","    fn dup2(&mut self,source:i32,target:i32)->io::Result<()>{\n        pstatus(unsafe{posix_spawn_file_actions_adddup2(self.0.as_mut_ptr(),source,target)})\n    }\n    fn chdir(&mut self,p:&Path)->io::Result<()>{")
proc+="\n"+fragment("wire.rs")+"\n"+fragment("capture.rs")
public=raw["process.rs"]
start=public.index("        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());",public.index("    pub fn wait_with_output"))
end=public.index("\n    }\n}",start)
body=public[start:end]
replacement='''        #[cfg(target_os = "dunit")]
        {
            let(mut stdout,mut stderr)=(Vec::new(),Vec::new());
            let drained=imp::drain_output(self.stdout.take().map(|p|p.inner),&mut stdout,
                                          self.stderr.take().map(|p|p.inner),&mut stderr);
            let status=self.wait()?;drained?;Ok(Output{status,stdout,stderr})
        }
        #[cfg(not(target_os = "dunit"))]
        {
'''+''.join("    "+line+"\n" for line in body.splitlines())+'''        }'''
public=public[:start]+replacement+public[end:]
files={"sys/pipe/mod.rs":pipe_mod,"sys/pipe/dunit.rs":fragment("pipe-dunit.rs"),"sys/process/mod.rs":proc_mod,"sys/process/dunit.rs":proc,"process.rs":public}
a.output.mkdir(parents=True,exist_ok=False)
for n,s in files.items():
 out=a.output/STD/n;out.parent.mkdir(parents=True,exist_ok=True);out.write_text(s);print(hashlib.sha256(s.encode()).hexdigest(),n)
