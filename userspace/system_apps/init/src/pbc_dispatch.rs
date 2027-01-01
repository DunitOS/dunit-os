//! Installed PBC provisioning authority. Only the private operator shell
//! endpoint can request a serialized worker; the root grant is never inherited.
use alloc::{format,string::String,vec::Vec};
use libdunit::{self as d,file_cap as c};
use crate::pbc_control::{self as wire,Request};
const CTRL:&str="pbc-generations-main";
const ROOT:&str="/persist/var/pbc";
const PBC:&str="/system/bin/pbc";
const BZIP2_STAGE:&str="pbc-stage-bzip2";
const BZIP2_PIN:&str="efbed50f87a571fcf3f87874c0819d7c0c328f51d861765ddebb02879b699aac";
const BZIP2_HEAD:&str="861ff850f8ed34b2ab382197079696df0dc5e1ec00558ae8295eba5d80e05653";
const BZIP2_EXE:&str="/persist/var/pbc/pbc-stage-bzip2/packages/bzip2/app/bzip2";
const CONFIG:&str="/system/services/pbc.toml";
const CONFIG_BYTES:&[u8]=b"name = \"pbc\"\nexec = \"/system/bin/pbc\"\nroot = \"var/pbc\"\ninbox = \"var/pbc-inbox\"\n";
const RW:u32=d::RIGHT_READ|d::RIGHT_WRITE;const RT:u32=d::RIGHT_READ|d::RIGHT_TRANSFER;
struct Handle(u32);impl Drop for Handle{fn drop(&mut self){d::handle_close(self.0);}}
struct Fd(u32);impl Drop for Fd{fn drop(&mut self){d::close(self.0 as usize);}}
pub(crate) struct Broker{root:Handle,network:Option<crate::installed_network::Network>}
fn handle(raw:isize)->Result<Handle,&'static str>{u32::try_from(raw).ok().filter(|h|*h!=0).map(Handle).ok_or("file capability unavailable")}
fn pid(raw:isize)->Result<u32,&'static str>{u32::try_from(raw).ok().filter(|h|*h!=0).ok_or("spawn failed")}
fn ensure(ok:bool,reason:&'static str)->Result<(),&'static str>{if ok{Ok(())}else{Err(reason)}}
pub(crate) fn from_boot()->Result<Option<Broker>,&'static str>{
    if d::argc()==2 {
        return match dunit::fs::metadata(CONFIG){Err(e) if e.raw_os_error()==d::ENOENT=>Ok(None),_=>Err("PBC policy without managed grant")};
    }
    ensure(matches!(d::argc(),4|5)&&d::arg(2)==Some("--managed-root=var/pbc"),"unexpected managed root")?;
    let num=d::arg(3).and_then(|s|s.strip_prefix("--managed-root-handle=")).and_then(|v|v.parse::<u32>().ok()).filter(|h|*h!=0).ok_or("missing scoped boot grant")?;
    let root=Handle(num);
    ensure(d::handle_rights(root.0)==(RW|d::RIGHT_TRANSFER) as isize,"unexpected boot grant rights")?;
    let bytes=dunit::fs::read_bounded(CONFIG,256).map_err(|_|"missing PBC policy")?;
    ensure(bytes.as_slice()==CONFIG_BYTES,"invalid PBC policy")?;
    let mut st=d::FileStat::default();ensure(c::stat(root.0,&mut st)==0&&st.file_type==d::FILE_TYPE_DIRECTORY,"invalid root type")?;
    let named=handle(c::open(ROOT,d::RIGHT_READ))?;
    ensure(c::relation(root.0,named.0)==c::Relation::Same as isize,"boot root identity mismatch")?;
    let raw=c::open(ROOT,RW);if raw>=0{drop(handle(raw)?);return Err("PBC root is ambient writable")};
    ensure(raw==d::EACCES,"PBC protection unavailable")?;
    let network=crate::installed_network::Network::from_boot()?;
    Ok(Some(Broker{root,network}))
}
fn send_grant(child:u32,h:&Handle,rights:u32,tag:&[u8;8])->Result<(),&'static str>{let mut b=[0u8;12];b[..8].copy_from_slice(tag);ensure(d::ipc_send_handle(child,h.0,rights,&b,8)==12,"worker grant refused")}
impl Broker {
 fn tick_network(&mut self){if let Some(ref mut network)=self.network{network.tick();}}
 fn shutdown_network(&mut self){if let Some(ref mut network)=self.network{if let Err(e)=network.shutdown(){super::emit(e);d::exit(3)}}}
 fn wait_child(&mut self,child:u32)->Result<d::WaitStatus,&'static str>{
    loop{
        self.tick_network();
        let mut status=d::WaitStatus::empty();let raw=d::wait(child,&mut status);
        if raw==d::EAGAIN{d::sleep_ms(10);continue;}
        return if raw==child as isize{Ok(status)}else{Err("worker wait failed; no retry")}
    }
 }
 fn ready(&mut self,child:u32)->Result<(),&'static str>{
    for _ in 0..1000{
        self.tick_network();
        let mut bytes=[0u8;256];let mut sender=0;let raw=d::ipc_recv_from(&mut bytes,&mut sender);
        if sender==child&&raw==11&&&bytes[..11]==b"PBC-READY-1"{return Ok(())}
        if raw<0&&raw!=d::EAGAIN{return Err("worker readiness receive failed")}
        d::sleep_ms(10);
    }Err("worker readiness timeout")
 }
 fn worker(&mut self,args:&[&str],input:Option<(&Handle,&Handle)>)->Result<(),&'static str>{
    let supervisor=format!("{}",d::get_pid());let mut argv:Vec<&str>=alloc::vec!["pbc","--managed-once",&supervisor,ROOT];argv.extend_from_slice(args);
    let child=pid(d::process::spawn_args(PBC,&argv))?;
    if let Err(e)=self.ready(child){let _=d::kill(child);let _=self.wait_child(child);return Err(e);}
    if let Err(e)=send_grant(child,&self.root,RW,b"PBCROOT1"){let _=d::kill(child);let _=self.wait_child(child);return Err(e);}
    if let Some((source,manifest))=input {
        if let Err(e)=send_grant(child,source,d::RIGHT_READ,b"PBCSRC01").and_then(|_|send_grant(child,manifest,d::RIGHT_READ,b"PBCMAN01")) {
            // Stage waits for both inputs before writes. Do not retry or kill a granted child mid-operation.
            let _=self.wait_child(child);return Err(e)
        }
    }
    let st=self.wait_child(child)?;
    ensure(st.exited()&&st.code==0,"PBC worker refused/failed; inspect its result")
 }
 fn ordinary(&mut self,path:&str,args:&[&str],env:&[&str])->Result<(),&'static str>{
    let start=dunit::time::Instant::now().map_err(|_|"ordinary worker clock unavailable")?;
    let child=pid(d::process::spawn_args_env(path,args,env))?;
    loop{
        self.tick_network();let mut status=d::WaitStatus::empty();let raw=d::wait(child,&mut status);
        if raw==child as isize{return ensure(status.exited()&&status.code==0,"ordinary PBC operation refused")}
        if raw!=d::EAGAIN{return Err("ordinary worker wait failed")}
        if start.elapsed().map_err(|_|"ordinary worker clock unavailable")?>=dunit::time::Duration::from_secs(30){
            let _=d::kill(child);let _=self.wait_child(child);return Err("ordinary PBC operation deadline")
        }
        d::sleep_ms(10);
    }
 }
 fn install_binary(&mut self)->Result<(),&'static str>{
    // First reviewed package only, never silently replace a selected graph.
    let raw=c::open_child(self.root.0,CTRL,d::RIGHT_READ);
    let fresh=raw==d::ENOENT;
    if !fresh{drop(handle(raw)?);self.ordinary(PBC,&["pbc","--managed-current",ROOT,CTRL,"none"],&[])?;}
    if let Some(network)=&mut self.network{network.fetch_for_install()?;}
    // Do not create any protected journal or candidate until an ordinary
    // worker has independently verified the fetched bytes.
    self.ordinary(PBC,&["pbc","--prepare-network-bundle"],&[])?;
    if fresh{self.worker(&["--init-generations",CTRL],None)?;}

    let source=handle(c::open("/tmp/pbc-network-prepared/packages",RT))?;
    let review=handle(c::open("/tmp/pbc-network-prepared/review.json",RT))?;
    self.worker(&["--stage",BZIP2_STAGE,BZIP2_PIN],Some((&source,&review)))?;
    self.worker(&["--activate",CTRL,BZIP2_STAGE,BZIP2_PIN,"none"],None)?;
    super::emit("PBC: reviewed bzip2 package generation selected; no OS activation");Ok(())
 }
 fn run_bzip2_help(&mut self)->Result<(),&'static str>{
    // Reopen the protected first generation read-only; the shell has no
    // write grant. This first fixed package runner accepts help only.
    self.ordinary(PBC,&["pbc","--managed-current",ROOT,CTRL,BZIP2_HEAD],&[])?;
    self.ordinary(BZIP2_EXE,&["bzip2","-h"],&["BZIP=","BZIP2="])
 }
 fn dispatch(&mut self,req:Request<'_>)->Result<(),&'static str>{match req {
    Request::Init=>self.worker(&["--init-generations",CTRL],None),
    Request::InstallBinary=>self.install_binary(),
    Request::InstallSource=>Err("installed source compiler context not provisioned; no binary fallback"),
    Request::RunBzip2Help=>self.run_bzip2_help(),
    Request::Stage{input,leaf,pin}=>{
      let base=format!("/persist/var/pbc-inbox/{}",input);
      let source=handle(c::open(&format!("{}/packages",base),RT))?;let manifest=handle(c::open(&format!("{}/review.json",base),RT))?;
      let mut st=d::FileStat::default();ensure(c::stat(source.0,&mut st)==0&&st.file_type==d::FILE_TYPE_DIRECTORY,"input packages must be a directory")?;
      ensure(c::stat(manifest.0,&mut st)==0&&st.file_type==d::FILE_TYPE_FILE,"input review must be a file")?;
      self.worker(&["--stage",leaf,pin],Some((&source,&manifest)))
    },
    Request::Select{leaf,pin,head}=>self.worker(&["--activate",CTRL,leaf,pin,head],None),
    Request::Rollback{leaf,pin,head}=>self.worker(&["--rollback",CTRL,leaf,pin,head],None),
    Request::Current{head}=>self.worker(&["--current",CTRL,head],None),
    Request::Reconcile{before,after}=>self.worker(&["--reconcile",CTRL,before,after],None),
 }}
}
fn spawn_shell()->Result<(u32,Fd),&'static str>{
    let mut fds=[0u32;2];let raw=d::syscall6(d::SYSCALL_LOCAL_SOCKET_PAIR,64|128,fds.as_mut_ptr() as usize,0,0,0,0);
    ensure(raw==0&&fds[0]>=3&&fds[1]>=3&&fds[0]!=fds[1],"private request pair failed")?;
    let server=Fd(fds[0]);let peer=Fd(fds[1]);
    let arg=format!("--pbc-control-fd={}",peer.0);
    use d::process::SpawnAction;
    let child=pid(d::process::spawn_args_env_actions(crate::installed_policy::SHELL,&["dsh",&arg],crate::installed_policy::SHELL_ENV,&[SpawnAction::Dup{src:peer.0,dst:peer.0}]))?;
    drop(peer);Ok((child,server))
}
fn response(fd:&Fd,bytes:&[u8])->Result<(),&'static str>{
    for _ in 0..1000{let n=d::write(fd.0 as usize,bytes);if n==d::EAGAIN{d::sleep_ms(10);continue;}return ensure(n==bytes.len() as isize,"response not delivered");}
    Err("response timed out")
}
impl Broker {
 fn supervise_shell(&mut self,child:u32,fd:Fd)->Result<d::WaitStatus,&'static str>{
   let mut fd=Some(fd);
   loop{
     self.tick_network();
     let mut status=d::WaitStatus::empty();let waited=d::wait(child,&mut status);
     if waited==child as isize{return Ok(status);}
     if waited!=d::EAGAIN{return Err("shell wait failed");}
     if let Some(ref endpoint)=fd {
       let mut input=[0u8;wire::MAX_REQUEST];let n=d::read(endpoint.0 as usize,&mut input);
       if n>0&&n as usize<=input.len(){
         let result=wire::parse(&input[..n as usize]).and_then(|req|self.dispatch(req));
         let reply=match result{Ok(())=>String::from("PBC1 OK"),Err(e)=>format!("PBC1 ERR {}",e)};
         if response(endpoint,reply.as_bytes()).is_err(){super::emit("PBC: response lost; inspect current head, no automatic retry");fd=None;}
       }else if n!=d::EAGAIN {fd=None;}
     }
     d::sleep_ms(10);
   }
 }
 pub(crate) fn run(mut self)->!{
   self.tick_network();
   for restart in 0..=2{
     let (child,fd)=match spawn_shell(){Ok(v)=>v,Err(e)=>{super::emit(e);self.shutdown_network();d::exit(3)}};
     super::emit(&format!("installed-system-v1: managed terminal spawned pid={}",child));
     match self.supervise_shell(child,fd){
       Ok(st) if st.exited()&&st.code==0=>{self.shutdown_network();d::exit(0)},
       Ok(_)=>super::emit("PBC: terminal failed; discarding request endpoint"),
       Err(e)=>{super::emit(e);let _=d::kill(child);let _=self.wait_child(child);self.shutdown_network();d::exit(3)}
     }
     if restart!=2{d::sleep_ms(40);}
   }self.shutdown_network();d::exit(3)
 }
}
