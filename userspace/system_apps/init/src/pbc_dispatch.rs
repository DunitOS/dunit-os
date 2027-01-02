//! Installed PBC provisioning authority. Only the private operator shell
//! endpoint can request a serialized worker; the root grant is never inherited.
use alloc::{format,string::String,vec::Vec};
use libdunit::{self as d,file_cap as c};
use crate::pbc_control::{self as wire,Request};
#[path="../../pbc_source_profile.rs"] mod source_profile;
const CTRL:&str="pbc-generations-main";
const ROOT:&str="/persist/var/pbc";
const PBC:&str="/system/bin/pbc";
const BZIP2_STAGE:&str="pbc-stage-bzip2";
const BZIP2_PIN:&str="efbed50f87a571fcf3f87874c0819d7c0c328f51d861765ddebb02879b699aac";
const BZIP2_HEAD:&str="861ff850f8ed34b2ab382197079696df0dc5e1ec00558ae8295eba5d80e05653";
const CONFIG:&str="/system/services/pbc.toml";
const CONFIG_BYTES:&[u8]=b"name = \"pbc\"\nexec = \"/system/bin/pbc\"\nroot = \"var/pbc\"\ninbox = \"var/pbc-inbox\"\n";
const RW:u32=d::RIGHT_READ|d::RIGHT_WRITE;const RT:u32=d::RIGHT_READ|d::RIGHT_TRANSFER;
struct Handle(u32);impl Drop for Handle{fn drop(&mut self){d::handle_close(self.0);}}
struct Fd(u32);impl Drop for Fd{fn drop(&mut self){d::close(self.0 as usize);}}
#[derive(Clone,Copy,PartialEq,Eq)]
enum SourceProfile{None,Bzip2,Zlib}
pub(crate) struct Broker{root:Handle,network:Option<crate::installed_network::Network>,source_profile:SourceProfile,ordinary_stuck:Option<u32>,managed_stuck:Option<u32>}
fn handle(raw:isize)->Result<Handle,&'static str>{u32::try_from(raw).ok().filter(|h|*h!=0).map(Handle).ok_or("file capability unavailable")}
fn pid(raw:isize)->Result<u32,&'static str>{u32::try_from(raw).ok().filter(|h|*h!=0).ok_or("spawn failed")}
fn ensure(ok:bool,reason:&'static str)->Result<(),&'static str>{if ok{Ok(())}else{Err(reason)}}
pub(crate) fn from_boot()->Result<Option<Broker>,&'static str>{from_boot_prefix(d::argc())}
// The only alternate caller has first checked the exact DWM child suffix.
// All existing managed/network handle indices and validations stay unchanged.
pub(super) fn from_boot_prefix(argc:usize)->Result<Option<Broker>,&'static str>{
    if argc==2 {
        return match dunit::fs::metadata(CONFIG){Err(e) if e.raw_os_error()==d::ENOENT=>Ok(None),_=>Err("PBC policy without managed grant")};
    }
    ensure(matches!(argc,4|5)&&d::arg(2)==Some("--managed-root=var/pbc"),"unexpected managed root")?;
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
    let network=crate::installed_network::Network::from_boot(argc)?;
    fn marked(path:&str,expected:&[u8])->Result<bool,&'static str>{
        match dunit::fs::read_bounded(path,64){
            Ok(raw) if raw.as_slice()==expected=>Ok(true),
            Err(e) if e.raw_os_error()==d::ENOENT=>Ok(false),
            _=>Err("invalid installed source policy"),
        }
    }
    let source_profile=match (marked(source_profile::MARKER_PATH,source_profile::MARKER)?,
                              marked(source_profile::ZLIB_MARKER_PATH,source_profile::ZLIB_MARKER)?){
        (false,false)=>SourceProfile::None,
        (true,false)=>SourceProfile::Bzip2,
        (false,true)=>SourceProfile::Zlib,
        (true,true)=>return Err("ambiguous installed source policy"),
    };
    if source_profile!=SourceProfile::None{
        if !network.as_ref().is_some_and(|n|n.request_fetch_available()){
            return Err("installed source requires one-shot HTTPS policy")
        }
        let raw=dunit::fs::read_bounded("/system/boot-services/pbc-fetch.v1",1024)
            .map_err(|_|"missing installed source fetch policy")?;
        let valid=match source_profile{
            SourceProfile::Bzip2=>raw.starts_with(b"DUNIT-PBC-SOURCE-FETCH-V1\n"),
            SourceProfile::Zlib=>raw.as_slice()==include_bytes!("../../pbc_zlib_fetch.policy"),
            SourceProfile::None=>false,
        };
        if !valid{return Err("installed source requires source fetch policy")}
    }
    Ok(Some(Broker{root,network,source_profile,ordinary_stuck:None,managed_stuck:None}))
}
fn send_grant(child:u32,h:&Handle,rights:u32,tag:&[u8;8])->Result<(),&'static str>{let mut b=[0u8;12];b[..8].copy_from_slice(tag);ensure(d::ipc_send_handle(child,h.0,rights,&b,8)==12,"worker grant refused")}
impl Broker {
 pub(super) fn tick_network(&mut self){
    if let Some(ref mut network)=self.network{network.tick();}
    if let Some(child)=self.ordinary_stuck{
        let mut status=d::WaitStatus::empty();
        if d::wait(child,&mut status)==child as isize{self.ordinary_stuck=None;super::emit("PBC: late ordinary worker retirement verified");}
    }
    if let Some(child)=self.managed_stuck{
        let mut status=d::WaitStatus::empty();
        if d::wait(child,&mut status)==child as isize{self.managed_stuck=None;super::emit("PBC: late managed writer retirement verified");}
    }
 }
 pub(super) fn shutdown_network(&mut self){
    if let Some(child)=self.ordinary_stuck.take(){self.retire_ordinary(child);}
    if self.ordinary_stuck.is_some(){super::emit("PBC ordinary worker retirement uncertain");d::exit(3)}
    if self.managed_stuck.is_some(){super::emit("PBC managed writer retirement uncertain");d::exit(3)}
    if let Some(ref mut network)=self.network{if let Err(e)=network.shutdown(){super::emit(e);d::exit(3)}}
 }
 fn wait_child(&mut self,child:u32)->Result<d::WaitStatus,&'static str>{
    loop{
        self.tick_network();
        let mut status=d::WaitStatus::empty();let raw=d::wait(child,&mut status);
        if raw==d::EAGAIN{d::sleep_ms(10);continue;}
        if raw==child as isize{return Ok(status)}
        // Never kill a possibly granted writer mid-transaction or issue
        // another writer while retirement remains uncertain.
        self.managed_stuck=Some(child);
        super::emit("PBC: managed writer retirement uncertain; retaining child");
        return Err("worker wait failed; no retry")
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
 fn retire_ordinary(&mut self,child:u32){
    let _=d::kill(child);
    for _ in 0..500{
        self.tick_network();let mut status=d::WaitStatus::empty();let raw=d::wait(child,&mut status);
        if raw==child as isize{return}
        if raw!=d::EAGAIN{break}
        d::sleep_ms(10);
    }
    self.ordinary_stuck=Some(child);
    super::emit("PBC: ordinary worker retirement uncertain; retaining child");
 }
 fn ordinary(&mut self,path:&str,args:&[&str],env:&[&str])->Result<(),&'static str>{self.ordinary_timeout(path,args,env,30)}
 fn ordinary_timeout(&mut self,path:&str,args:&[&str],env:&[&str],seconds:u64)->Result<(),&'static str>{
    ensure(self.ordinary_stuck.is_none(),"ordinary worker retirement uncertain; no retry")?;
    let start=dunit::time::Instant::now().map_err(|_|"ordinary worker clock unavailable")?;
    let child=pid(d::process::spawn_args_env(path,args,env))?;
    loop{
        self.tick_network();let mut status=d::WaitStatus::empty();let raw=d::wait(child,&mut status);
        if raw==child as isize{return ensure(status.exited()&&status.code==0,"ordinary PBC operation refused")}
        if raw!=d::EAGAIN{self.retire_ordinary(child);return Err("ordinary worker wait failed")}
        match start.elapsed(){
            Ok(elapsed) if elapsed<dunit::time::Duration::from_secs(seconds)=>{},
            _=>{self.retire_ordinary(child);return Err("ordinary PBC operation deadline")},
        }
        d::sleep_ms(10);
    }
 }
 fn install_binary(&mut self)->Result<(),&'static str>{
    if self.source_profile!=SourceProfile::None{return Err("source-only installed profile has no binary fallback")}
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
 fn install_source(&mut self,profile:SourceProfile)->Result<(),&'static str>{
    if self.source_profile!=profile{return Err("installed source compiler context not provisioned; no binary fallback")}
    let (stage,pin,build,review_path,check,prepare,message)=match profile{
        SourceProfile::Bzip2=>(BZIP2_STAGE,source_profile::REVIEW_PIN,source_profile::BUILD,source_profile::REVIEW_PATH,
            "--check-installed-source","--prepare-installed-source","PBC: reviewed native source bzip2 package generation selected; no OS activation"),
        SourceProfile::Zlib=>("pbc-stage-zlib",source_profile::ZLIB_REVIEW_PIN,source_profile::ZLIB_BUILD,source_profile::ZLIB_REVIEW_PATH,
            "--check-installed-zlib-source","--prepare-installed-zlib-source","PBC: reviewed native source zlib package generation selected; no OS activation"),
        SourceProfile::None=>return Err("missing installed source profile"),
    };
    let raw=c::open_child(self.root.0,CTRL,d::RIGHT_READ);
    let fresh=raw==d::ENOENT;
    if !fresh{drop(handle(raw)?);self.ordinary(PBC,&["pbc","--managed-current",ROOT,CTRL,"none"],&[])?;}
    let old=c::open_child(self.root.0,stage,d::RIGHT_READ);
    if old!=d::ENOENT{if old>=0{drop(handle(old)?);}return Err("source generation candidate already exists or unavailable")}
    // Ordinary context verification precedes the broker's sole HTTPS request.
    self.ordinary_timeout(PBC,&["pbc",check],&[],180)?;
    self.network.as_mut().ok_or("source network unavailable")?.fetch_for_install()?;
    // The ordinary worker rechecks exact source/tool/output pins and builds
    // only in /tmp. No protected transaction begins before this succeeds.
    self.ordinary_timeout(PBC,&["pbc",prepare],&[],660)?;
    if fresh{self.worker(&["--init-generations",CTRL],None)?;}
    let source=handle(c::open(build,RT))?;
    let review=handle(c::open(review_path,RT))?;
    self.worker(&["--stage",stage,pin],Some((&source,&review)))?;
    self.worker(&["--activate",CTRL,stage,pin,"none"],None)?;
    super::emit(message);Ok(())
 }
 fn run_selected(&mut self,package:&str,head:&str,help:bool)->Result<(),&'static str>{
    // PBC reopens the exact protected selection and launches unprivileged.
    let mut args=alloc::vec!["pbc","--managed-run",ROOT,CTRL,head,package];
    if help{args.push("-h");}
    self.ordinary(PBC,&args,&[])
 }
 fn dispatch(&mut self,req:Request<'_>)->Result<(),&'static str>{
    ensure(self.ordinary_stuck.is_none()&&self.managed_stuck.is_none(),"PBC worker retirement uncertain; no retry")?;
    match req {
    Request::Init=>self.worker(&["--init-generations",CTRL],None),
    Request::InstallBinary=>self.install_binary(),
    Request::InstallSource=>self.install_source(SourceProfile::Bzip2),
    Request::InstallZlibSource=>self.install_source(SourceProfile::Zlib),
    Request::RunBzip2Help=>self.run_selected("bzip2",if self.source_profile==SourceProfile::Bzip2{source_profile::HEAD}else{BZIP2_HEAD},true),
    Request::RunSelected{package,head,help}=>self.run_selected(package,head,help),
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
