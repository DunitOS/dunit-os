#![no_std]
#![no_main]
extern crate alloc;
use alloc::{format,vec::Vec};
use libdunit::{self as d,file_cap as c};
const ROOT:&str="/persist/var/managed-test";
const PBC:&str="/system/bin/pbc";
const RW:u32=d::RIGHT_READ|d::RIGHT_WRITE;
const RT:u32=d::RIGHT_READ|d::RIGHT_TRANSFER;
const A:&str="ff4da9fd03bfb1713ac3bcf3f7c9db983474518985fc14118acf3a7d83c49404";
const B:&str="2b307c32c6a9999ee074d66a427b891438c17098a11eef20b5143173606a6238";
const H1:&str="1619cb0d816835e4548bdc36bb3fcea80569bedcef1d08f0fd5c804ac41e5d28";
const H2:&str="6d3abc23cc7d3647322df018501f5e43c24d91d91797ee8dd33df0e7da804a78";
const H3:&str="644c135c6266f29f7000b135cb2fd3ee6543f44aac9adf519529c3f31d5bd756";
const WRONG:&str="ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
const CTRL:&str="pbc-generations-main";
const IA:(&str,&str)=("/persist/var/pbc-input-a/packages","/persist/var/pbc-input-a/review.json");
const IB:(&str,&str)=("/persist/var/pbc-input-b/packages","/persist/var/pbc-input-b/review.json");
fn ensure(ok:bool,what:&'static str)->Result<(),&'static str>{if ok{Ok(())}else{Err(what)}}
fn handle(raw:isize)->Result<u32,&'static str>{u32::try_from(raw).ok().filter(|h|*h!=0).ok_or("handle")}
fn wait(pid:u32,code:i32)->Result<(),&'static str>{
    for _ in 0..1000 {let mut s=d::WaitStatus::empty();let raw=d::wait(pid,&mut s);if raw==d::EAGAIN{d::sleep_ms(10);continue;}return ensure(raw==pid as isize&&s.exited()&&s.code==code,"child exit");}
    Err("child wait timeout")
}
fn transfer(pid:u32,h:u32,rights:u32,tag:&[u8;8])->Result<(),&'static str>{
    let mut packet=[0u8;12];packet[..8].copy_from_slice(tag);
    ensure(d::ipc_send_handle(pid,h,rights,&packet,8)==12,"attached grant send")
}
fn dispatch(h:u32,path:&str,rights:u32,args:&[&str],input:Option<(&str,&str)>,code:i32)->Result<(),&'static str>{
    let pid=format!("{}",d::get_pid());
    let mut argv:Vec<&str>=alloc::vec!["pbc","--managed-once",&pid,path];argv.extend_from_slice(args);
    let child=handle(d::process::spawn_args(PBC,&argv))?;
    let mut ready=[0u8;11];let mut sender=0u32;
    ensure(d::ipc_recv_blocking_from(&mut ready,&mut sender,10000)==11&&sender==child&&ready==*b"PBC-READY-1","PBC readiness")?;
    transfer(child,h,rights,b"PBCROOT1")?;
    if let Some((source,manifest))=input{
        let source=handle(c::open(source,RT))?;let manifest=handle(c::open(manifest,RT))?;
        transfer(child,source,d::RIGHT_READ,b"PBCSRC01")?;transfer(child,manifest,d::RIGHT_READ,b"PBCMAN01")?;
        ensure(d::handle_close(source)==0&&d::handle_close(manifest)==0,"close source grants")?;
    }
    wait(child,code)
}
fn absent(path:&str)->Result<(),&'static str>{ensure(c::open(path,d::RIGHT_READ)==d::ENOENT,"unexpected failed-operation residue")}
fn probe()->Result<(),&'static str>{
    for root in [ROOT,"/var/managed-test"]{
        let path=format!("{}/pbc-stage-a/packages/demo/app/demo.data",root);
        let f=handle(c::open(&path,d::RIGHT_READ))?;let mut out=[0u8;32];
        ensure(c::read_at(f,0,&mut out)==20&&&out[..20]==b"old inert candidate\n","ungranted read")?;ensure(d::handle_close(f)==0,"close read")?;
        ensure(d::open(&path,d::OPEN_WRITE)==d::EACCES,"ambient write")?;
        ensure(d::open(&path,d::OPEN_WRITE|d::OPEN_TRUNC)==d::EACCES,"ambient truncate")?;
        ensure(c::open(&path,RW)==d::EACCES,"ambient cap write")?;
        ensure(d::unlink(&path)==d::EACCES,"ambient remove")?;
        ensure(d::rename(&path,"/var/escaped-pbc")==d::EACCES,"ambient rename")?;
        ensure(d::mkdir(&format!("{}/denied-dir",root))==d::EACCES,"ambient mkdir")?;
        let r=handle(c::open(root,d::RIGHT_READ))?;
        ensure(c::create_child(r,"denied-file",d::FILE_TYPE_FILE,RW)==d::EPERM,"readonly cap create")?;
        ensure(d::handle_close(r)==0,"close root read")?;
    }
    let r=handle(c::open("/var",RW))?;ensure(c::open_child(r,"managed-test",RW)==d::EACCES,"ambient parent delegation")?;ensure(d::handle_close(r)==0,"close parent")?;
    let p=handle(d::process::spawn_args(PBC,&["pbc","--managed-current",ROOT,CTRL,H3]))?;wait(p,0)?;
    d::println("[PBC-MANAGED-FIXTURE] ordinary read-only denial PASS");Ok(())
}
fn verify_stage(leaf:&str,pin:&str)->Result<(),&'static str>{
    let packages=format!("{}/{}/packages",ROOT,leaf);let review=format!("{}/{}/review.json",ROOT,leaf);
    let pid=handle(d::process::spawn_args(PBC,&["pbc","--verify-stage",&packages,&review,pin]))?;wait(pid,0)
}
fn init()->Result<(),&'static str>{
    ensure(d::arg(1)==Some("--installed-system-v1"),"boot profile")?;
    let h=d::arg(2).and_then(|s|s.strip_prefix("--managed-root-handle=")).and_then(|s|s.parse::<u32>().ok()).filter(|v|*v!=0).ok_or("missing scoped boot grant")?;
    let existing=c::open(&format!("{}/{}/commit-000003",ROOT,CTRL),d::RIGHT_READ);
    if existing==d::ENOENT {
        dispatch(h,"/persist/var",RW,&["--init-generations","pbc-generations-wrong"],None,1)?;
        dispatch(h,ROOT,d::RIGHT_READ,&["--init-generations","pbc-generations-ro"],None,1)?;
        absent("/persist/var/pbc-generations-wrong")?;absent(&format!("{}/pbc-generations-ro",ROOT))?;
        dispatch(h,ROOT,RW,&["--stage","pbc-stage-bad",WRONG],Some(IA),1)?;absent(&format!("{}/pbc-stage-bad",ROOT))?;
        dispatch(h,ROOT,RW,&["--stage","pbc-stage-a",A],Some(IA),0)?;
        dispatch(h,ROOT,RW,&["--stage","pbc-stage-a",A],Some(IA),1)?;
        dispatch(h,ROOT,RW,&["--stage","pbc-stage-b",B],Some(IB),0)?;
        dispatch(h,ROOT,RW,&["--init-generations",CTRL],None,0)?;
        dispatch(h,ROOT,RW,&["--activate",CTRL,"pbc-stage-a",A,"none"],None,0)?;
        dispatch(h,ROOT,RW,&["--activate",CTRL,"pbc-stage-b",B,WRONG],None,1)?;
        dispatch(h,ROOT,RW,&["--activate",CTRL,"pbc-stage-b",B,H1],None,0)?;
        dispatch(h,ROOT,RW,&["--rollback",CTRL,"pbc-stage-a",A,H2],None,0)?;
        dispatch(h,ROOT,RW,&["--current",CTRL,H3],None,0)?;
        d::println("[PBC-MANAGED-FIXTURE] initial journal A-B-A PASS");
    }else{
        ensure(d::handle_close(handle(existing)?)==0,"close reopened journal")?;
        dispatch(h,ROOT,RW,&["--current",CTRL,H3],None,0)?;
        dispatch(h,ROOT,RW,&["--current",CTRL,H2],None,1)?;
        d::println("[PBC-MANAGED-FIXTURE] same disk reopen PASS");
    }
    ensure(d::handle_close(h)==0,"close init grant")?;
    verify_stage("pbc-stage-a",A)?;verify_stage("pbc-stage-b",B)?;
    let p=handle(d::process::spawn_args("/system/bin/init",&["init","--probe"]))?;wait(p,0)?;
    let fsck=handle(d::process::spawn_args("/system/bin/fsck_dunit",&["fsck_dunit"]))?;wait(fsck,0)?;
    d::println("[PBC-MANAGED-FIXTURE] PASS actual PBC protected transaction");Ok(())
}
#[panic_handler]fn panic(_: &core::panic::PanicInfo<'_>)->!{d::println("[PBC-MANAGED-FIXTURE] PANIC");d::exit(2)}
#[no_mangle]pub extern "C" fn _start(argc:usize,argv:d::RawArgv,envp:d::RawEnvp)->!{
    d::init_runtime(argc,argv,envp);
    let r=if d::arg(1)==Some("--probe"){probe()}else{init()};
    match r{Ok(())=>d::exit(0),Err(e)=>{d::println(&format!("[PBC-MANAGED-FIXTURE] FAIL {}",e));d::exit(1)}}
}
