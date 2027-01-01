#![no_std]
#![no_main]
//! Disposable installed fixture: scoped grant to one ordinary worker.
extern crate alloc;
use alloc::format;
use libdunit::{self as d,file_cap as c};
const ROOT:&str="/var/managed-test";
const ALIAS:&str="/persist/var/managed-test";
const PROOF:&[u8]=b"DUNIT-MANAGED-FIXTURE-V1";
const RW:u32=d::RIGHT_READ|d::RIGHT_WRITE;
fn ensure(ok:bool,what:&'static str)->Result<(),&'static str>{if ok{Ok(())}else{Err(what)}}
fn handle(raw:isize)->Result<u32,&'static str>{u32::try_from(raw).ok().filter(|h|*h!=0).ok_or("handle")}
fn argnum(index:usize)->Result<u32,&'static str>{d::arg(index).and_then(|v|v.parse().ok()).filter(|h|*h!=0).ok_or("argument")}
fn denied(path:&str)->Result<(),&'static str>{
    ensure(d::open(path,d::OPEN_WRITE)==d::EACCES,"ambient write")?;
    ensure(d::open(path,d::OPEN_WRITE|d::OPEN_TRUNC)==d::EACCES,"ambient truncate")?;
    ensure(d::open(path,d::OPEN_READ|d::OPEN_CREATE)==d::EACCES,"ambient create")?;
    ensure(c::open(path,RW)==d::EACCES,"ambient cap write")?;
    ensure(d::unlink(path)==d::EACCES,"ambient unlink")?;
    ensure(d::rename(path,"/var/escaped-proof")==d::EACCES,"ambient rename")
}
fn ambient_denials()->Result<(),&'static str>{
    for root in [ROOT,ALIAS]{
        let file=format!("{}/owner-proof",root); denied(&file)?;
        let new=format!("{}/denied-dir",root); ensure(d::mkdir(&new)==d::EACCES,"ambient mkdir")?;
        let cap=handle(c::open(root,d::RIGHT_READ))?;
        ensure(c::create_child(cap,"denied-file",d::FILE_TYPE_FILE,RW)==d::EPERM,"readonly cap create")?;
        ensure(d::handle_close(cap)==0,"close read cap")?;
    }
    let var=handle(c::open("/var",RW))?;
    ensure(c::open_child(var,"managed-test",RW)==d::EACCES,"ambient parent delegation")?;
    ensure(d::handle_close(var)==0,"close ambient parent")
}
fn verify(h:u32)->Result<(),&'static str>{
    let mut out=[0u8;32];
    ensure(c::read_at(h,0,&mut out)==PROOF.len() as isize && &out[..PROOF.len()]==PROOF,"proof bytes")?;
    ensure(c::read_at(h,PROOF.len() as u64,&mut out[..1])==0,"proof EOF")
}
fn worker()->Result<(),&'static str>{
    let parent=argnum(2)?;
    let mut msg=[0u8;8]; let mut sender=0; let mut attachment=0;
    ensure(d::ipc_recv_handle(&mut msg,&mut sender,&mut attachment)==d::EAGAIN,"receive opt-in")?;
    ensure(d::ipc_send(parent,b"READY")==5,"worker ready")?;
    ensure(d::ipc_recv_handle_blocking(&mut msg,&mut sender,&mut attachment,10000)==8,"receive grant")?;
    ensure(sender==parent && attachment!=0 && msg[..4]==*b"MGR1" && u32::from_le_bytes(msg[4..8].try_into().unwrap())==attachment,"grant provenance")?;
    let h=attachment;
    let mut st=d::FileStat::default(); ensure(c::stat(h,&mut st)==0 && st.file_type==d::FILE_TYPE_DIRECTORY,"root kind")?;
    let r=handle(c::open(ROOT,d::RIGHT_READ))?;
    ensure(c::relation(h,r)==c::Relation::Same as isize,"grant root identity")?;
    ensure(d::handle_close(r)==0,"close root read")?;
    ensure(c::remove(h)==d::EACCES,"root immutable")?;
    ambient_denials()?;
    let old=c::open_child(h,"owner-proof",d::RIGHT_READ);
    if old==d::ENOENT {
        let stage=handle(c::create_child(h,"owner-stage",d::FILE_TYPE_FILE,RW))?;
        ensure(c::write_at(stage,0,PROOF)==PROOF.len() as isize,"owner write")?;
        ensure(c::sync(stage)==0,"owner sync")?;
        let outside=handle(c::open("/var",RW))?;
        ensure(c::move_to(stage,outside,"escaped-proof")==d::EACCES,"cross scope move")?;
        ensure(d::handle_close(outside)==0,"close outside")?;
        ensure(c::move_to(stage,h,"owner-proof")==0,"owner move")?;
        ensure(c::sync(h)==0,"owner root sync")?;
        verify(stage)?; ensure(d::handle_close(stage)==0,"close stage")?;
        d::println("[MANAGED-FIXTURE] owner created and verified");
    } else {let old=handle(old)?;verify(old)?;ensure(d::handle_close(old)==0,"close reopened")?;d::println("[MANAGED-FIXTURE] reopened verified");}
    ensure(d::handle_close(h)==0,"close owner grant")?;Ok(())
}
fn probe()->Result<(),&'static str>{
    ambient_denials()?;
    let f=handle(c::open("/persist/var/managed-test/owner-proof",d::RIGHT_READ))?;verify(f)?;
    ensure(d::handle_close(f)==0,"close probe")?;
    d::println("[MANAGED-FIXTURE] ungranted ordinary process read-only PASS");Ok(())
}
fn wait(pid:u32)->Result<(),&'static str>{
    for _ in 0..1000 {
        let mut a=d::WaitStatus::empty();
        let raw=d::wait(pid,&mut a);
        if raw==d::EAGAIN {d::sleep_ms(10);continue;}
        return ensure(raw==pid as isize&&a.exited()&&a.code==0,"child exit")
    }
    Err("child wait timeout")
}
fn init()->Result<(),&'static str>{
    ensure(d::arg(1)==Some("--installed-system-v1"),"boot profile")?;
    let h=d::arg(2).and_then(|s|s.strip_prefix("--managed-root-handle=")).and_then(|s|s.parse::<u32>().ok()).filter(|v|*v!=0).ok_or("missing scoped boot grant")?;
    let pid=format!("{}",d::get_pid());
    let child=handle(d::process::spawn_args("/system/bin/init",&["init","--managed-worker",&pid]))?;
    let mut ready=[0;5];let mut sender=0;ensure(d::ipc_recv_blocking_from(&mut ready,&mut sender,10000)==5&&sender==child&&ready==*b"READY","worker readiness")?;
    ensure(d::ipc_send_handle(child,h,RW,b"MGR1\0\0\0\0",4)==8,"attenuated transfer")?;
    ensure(d::handle_close(h)==0,"init closes grant")?;
    wait(child)?;
    let probe=handle(d::process::spawn_args("/system/bin/init",&["init","--probe"]))?;wait(probe)?;
    let checker=handle(d::process::spawn_args("/system/bin/fsck_dunit",&["fsck_dunit"]))?;wait(checker)?;
    d::println("[MANAGED-FIXTURE] PASS scoped grant and ordinary ambient denials");Ok(())
}
#[panic_handler]fn panic(_: &core::panic::PanicInfo<'_>)->!{d::println("[MANAGED-FIXTURE] PANIC");d::exit(2)}
#[no_mangle]pub extern "C" fn _start(argc:usize,argv:d::RawArgv,envp:d::RawEnvp)->!{
    d::init_runtime(argc,argv,envp);
    let result=match d::arg(1){Some("--managed-worker")=>worker(),Some("--probe")=>probe(),_=>init()};
    match result {Ok(())=>d::exit(0),Err(e)=>{d::println(&format!("[MANAGED-FIXTURE] FAIL {}",e));d::exit(1)}}
}
