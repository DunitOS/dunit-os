//! Narrow opt-in PID 1 supervisor for a single sealed Wing cohort. Existing
//! local pairs + explicit initial dup and existing direct-child grant only.
//! No ordinary service launch path, public registry or transferable authority.
use super::{cohort_policy as policy,log,parse_u32,push_u32,push_i32};
use alloc::string::String;
use dunit::{fs,io::Read,process::Child,Error,Result};
use libdunit::process::WingCohortLaunch;
#[cfg(feature = "private-wing-dwm-cohort-fixture")]
use {super::cohort_dwm_policy as dwm_policy, super::cohort_graceful_policy as graceful, libdunit::private_wing_dwm_fixture as dwm_wire};
#[cfg(feature = "private-wing-audio-fixture")]
use libdunit::private_wing_audio_fixture as audio_wire;

const CATALOG:&str="/system/boot-services/native-wing-cohort.conf";
const SELECT_TIMEOUT_MS:u64=30_000;
const GRANT_TIMEOUT_MS:u64=20_000;
const UI_EXIT_GRACE_MS:u64=5_000;
const RETIRE_TIMEOUT_MS:u64=15_000;
const PRIVATE_FLAGS:usize=64|128;
#[cfg(feature = "private-wing-dwm-cohort-fixture")]
const DWM_READY_TIMEOUT_MS:u64=60_000;
#[cfg(feature = "private-wing-dwm-cohort-fixture")]
const DWM_LAUNCH_TIMEOUT_MS:u64=120_000;
#[cfg(feature = "private-wing-dwm-cohort-fixture")]
const DWM_BOOTSTRAP_TIMEOUT_MS:u64=15_000;

// Live MemFS currently does not seal /system/lib's dynamic closure. For
// this developer qualification admit only actual sealed static ET_EXEC roles;
// do not grant an interpreter or dynamic dependency loaded from mutable files.
fn static_role(path:&str)->Result<()> {
 let mut file=fs::File::open(path)?;let metadata=file.metadata()?;
 if metadata.file_type!=fs::FileType::File{return Err(Error(libdunit::EACCES));}
 let mut header=[0u8;64];file.read_exact(&mut header)?;
 let u16at=|i:usize|u16::from_le_bytes(header[i..i+2].try_into().unwrap());
 let u64at=|i:usize|u64::from_le_bytes(header[i..i+8].try_into().unwrap());
 if &header[..7]!=b"\x7fELF\x02\x01\x01"||u16at(16)!=2||u16at(18)!=62||u16at(52)!=64||u16at(54)!=56||u64at(24)==0{return Err(Error(libdunit::EACCES));}
 let offset=u64at(32);let count=u16at(56) as u64;
 if offset<64||count==0||count>128||offset.checked_add(count*56).is_none_or(|end|end>metadata.len){return Err(Error(libdunit::EACCES));}
 file.seek(fs::SeekFrom::Start(offset))?;let mut has_load=false;
 for _ in 0..count{let mut ph=[0u8;56];file.read_exact(&mut ph)?;match u32::from_le_bytes(ph[..4].try_into().unwrap()){
  1=>has_load=true,2|3=>return Err(Error(libdunit::EACCES)),_=>{}}}
 file.close()?;if !has_load{return Err(Error(libdunit::EACCES));}Ok(())
}
fn now_ms()->Result<u64>{u64::try_from(dunit::time::kernel_uptime()?.as_millis()).map_err(|_|Error(libdunit::EIO))}
struct Endpoint(Option<u32>);
impl Endpoint {
 fn new(fd:u32)->Self{Self(Some(fd))}
 fn fd(&self)->Result<u32>{self.0.ok_or(Error(libdunit::EBADF))}
 fn close(&mut self)->Result<()> {if let Some(fd)=self.0 {let v=libdunit::close(fd as usize);if v<0 && v!=libdunit::EBADF{return Err(Error(v));}self.0=None;}Ok(())}
 fn read(&self,data:&mut[u8])->isize{self.0.map_or(libdunit::EBADF,|fd|libdunit::read(fd as usize,data))}
 fn send(&self,data:&[u8])->isize{self.0.map_or(libdunit::EBADF,|fd|libdunit::write(fd as usize,data))}
 #[cfg(feature = "private-wing-dwm-cohort-fixture")]
 fn peer_open(&self)->Result<bool>{
  let mut info=[0u8;32];let r=libdunit::syscall6(libdunit::SYSCALL_LOCAL_PACKET_OP,0,self.fd()? as usize,info.as_mut_ptr() as usize,info.len(),0,0);
  if r!=0{return Err(Error(if r<0{r}else{libdunit::EIO}));}
  let u32at=|i:usize|u32::from_le_bytes(info[i*4..i*4+4].try_into().unwrap());
  if u32at(0)!=1||u32at(1)!=32||u32at(2)!=1||u32at(6)!=0||u32at(7)!=0||u32at(5)&!31!=0{return Err(Error(libdunit::EIO));}
  Ok(u32at(5)&1!=0)
 }
}
impl Drop for Endpoint{fn drop(&mut self){let _=self.close();}}
fn pair()->Result<[Endpoint;2]>{
 let mut fds=[u32::MAX;2];let result=libdunit::syscall6(libdunit::SYSCALL_LOCAL_SOCKET_PAIR,PRIVATE_FLAGS,fds.as_mut_ptr() as usize,0,0,0,0);
 if result<0{return Err(Error(result));}
 let [a,b]=fds;let ends=[Endpoint::new(a),Endpoint::new(b)];
 if result!=0||a==b||fds.iter().any(|&v|v<3||v==u32::MAX||matches!(v,20|21|22)){return Err(Error(libdunit::EIO));}
 Ok(ends)
}
struct OwnedChild{child:Child,role:&'static str,reaped:bool,kill_sent:bool,
 #[cfg(feature = "private-wing-dwm-cohort-fixture")]
 actual_status:Option<dunit::process::ExitStatus>,
}
impl OwnedChild {
 fn new(child:Child,role:&'static str)->Self{Self{child,role,reaped:false,kill_sent:false,
  #[cfg(feature = "private-wing-dwm-cohort-fixture")] actual_status:None}}
 fn id(&self)->u32{self.child.id()}
 fn observe(&mut self)->Result<bool>{if self.reaped{return Ok(true);}if let Some(status)=self.child.try_wait()?{self.reaped=true;
  #[cfg(feature = "private-wing-dwm-cohort-fixture")] {self.actual_status=Some(status);}
  let mut msg=String::from("WING-COHORT: reaped role=");msg.push_str(self.role);msg.push_str(" kind=");push_i32(&mut msg,status.kind());msg.push_str(" code=");push_i32(&mut msg,status.raw_code());log(&msg);}Ok(self.reaped)}
 #[cfg(feature = "private-wing-dwm-cohort-fixture")]
 fn graceful_observation(&mut self)->graceful::Observation{
  match self.observe(){
   Ok(false)=>graceful::Observation::Live,
   Ok(true)=>self.actual_status.map_or(graceful::Observation::WaitError,|s|graceful::Observation::Exited{kind:s.kind(),code:s.raw_code()}),
   Err(_)=>graceful::Observation::WaitError,
  }
 }
 fn retire(&mut self)->Result<bool>{if self.observe()?{return Ok(true);}if !self.kill_sent {self.child.kill()?;self.kill_sent=true;}self.observe()}
}
fn spawn(role:&'static str,path:&str,launch:WingCohortLaunch)->Result<OwnedChild>{
 // Actual owner-bound pairs are CLOEXEC. Refuse any other ambient
 // non-stdio descriptor before spawning a privileged-profile child.
 // Native fcntl command 0 returns descriptor CLOEXEC bit (not POSIX cmd 1).
 for fd in 3..1024 {
  match libdunit::syscall3(libdunit::SYSCALL_FCNTL,fd,0,0){libdunit::EBADF|1=>{},_=>return Err(Error(libdunit::EACCES))}
 }
 // Only typed private endpoints were created here and each is CLOEXEC in
 // inherited snapshots; explicit Dup actions preserve only the selected ends.
 Ok(OwnedChild::new(Child::spawn_private_wing_role(path,launch)?,role))
}
fn cleanup_endpoint(endpoint:&mut Endpoint){if endpoint.close().is_err(){log("WING-COHORT: endpoint close failed; retaining owner for retry");}}

#[cfg(feature = "private-wing-audio-fixture")]
struct AudioOwner {
 // One pair in the historical profile, two independent pairs in the explicit
 // replacement profile. No peer transfer or audio authority to UI/Net/DWM.
 #[cfg(feature="private-wing-scoped-pair-audio")]
 reserve:[Endpoint;2], // service peer, then dormant future Web client
 service_end:Endpoint, web_end:Endpoint, child:Option<OwnedChild>, wait_failed:bool,
}
#[cfg(feature = "private-wing-audio-fixture")]
impl AudioOwner {
 #[cfg(not(feature="private-wing-scoped-pair-audio"))]
 fn prepare()->Result<Self>{
  let [service_end,web_end]=pair()?;
  if service_end.fd()?==audio_wire::AUDIO_FD||web_end.fd()?==audio_wire::AUDIO_FD{return Err(Error(libdunit::EACCES));}
  Ok(Self{service_end,web_end,child:None,wait_failed:false})
 }
 #[cfg(feature="private-wing-scoped-pair-audio")]
 fn prepare_pair()->Result<Self>{
  // Called only for an accepted SELECT, after DWM bootstrap, before spawning
  // any auxiliary. Two separate syscalls; distinct FD numbers alone cannot
  // establish different underlying socket pairs.
  let [service_end,web_end]=pair()?;
  let reserve=pair()?;
  let fds=[service_end.fd()?,web_end.fd()?,reserve[0].fd()?,reserve[1].fd()?];
  if !audio_wire::valid_pair_source_fds(&fds){return Err(Error(libdunit::EACCES));}
  Ok(Self{service_end,web_end,reserve,child:None,wait_failed:false})
 }
 fn start(&mut self)->Result<()> {
  if self.child.is_some(){return Err(Error(libdunit::EACCES));}
  #[cfg(not(feature="private-wing-scoped-pair-audio"))]
  let launch=WingCohortLaunch::AudioService{fd:self.service_end.fd()?};
  #[cfg(feature="private-wing-scoped-pair-audio")]
  let launch=WingCohortLaunch::AudioServicePair{fds:[self.service_end.fd()?,self.reserve[0].fd()?]};
  let child=spawn("Audio",audio_wire::SERVICE,launch)?;
  self.child=Some(child); // retain actual child before any fallible close
  self.service_end.close()?;
  #[cfg(feature="private-wing-scoped-pair-audio")]
  {
   self.reserve[0].close()?;
   let mut msg=String::from("WING-AUDIO: actual fixed two-peer service pid=");
   push_u32(&mut msg,self.child.as_ref().unwrap().id());log(&msg);
  }
  Ok(())
 }
 fn observe(&mut self){
  // The present protocol is one stream per endpoint. A real service reap is
  // recorded independently; ending playback must not kill the browser.
  if let Some(child)=self.child.as_mut(){
   if child.observe().is_err()&&!self.wait_failed{self.wait_failed=true;log("WING-AUDIO: actual service wait failed; retaining owner");}
  }
 }
 fn graceful_observation(&mut self)->graceful::Observation{
  self.child.as_mut().map_or(graceful::Observation::WaitError,OwnedChild::graceful_observation)
 }
 fn retire(&mut self)->bool {
  cleanup_endpoint(&mut self.service_end);cleanup_endpoint(&mut self.web_end);
  let child_done=self.child.as_mut().is_none_or(|child|child.retire().unwrap_or(false));
  #[cfg(feature="private-wing-scoped-pair-audio")]
  for ep in &mut self.reserve{cleanup_endpoint(ep);}
  #[cfg(feature="private-wing-scoped-pair-audio")]
  let child_done=child_done&&self.reserve.iter().all(|e|e.0.is_none());
  child_done&&self.service_end.0.is_none()&&self.web_end.0.is_none()
 }
}

#[cfg(feature = "private-wing-dwm-cohort-fixture")]
struct DwmOwner {
 child:OwnedChild, report:Endpoint, passed_report:Endpoint, tracker:dwm_policy::Tracker,
 report_ended:bool, report_unreadable:bool, wait_failed:bool, cancel_sent:bool,
}
#[cfg(feature = "private-wing-dwm-cohort-fixture")]
impl DwmOwner {
 fn new(child:OwnedChild,report:Endpoint,passed_report:Endpoint)->Self{
  let tracker=dwm_policy::Tracker::new(child.id());
  Self{child,report,passed_report,tracker,report_ended:false,report_unreadable:false,wait_failed:false,cancel_sent:false}
 }
 fn read_report(&mut self)->Option<dwm_policy::Event>{
  if self.report_ended{return None;}
  if self.report_unreadable {
   // An oversized or attached native packet remains at queue head. Never
   // interpret it as a valid report, nor claim a UI reap from peer closure.
   if self.report.peer_open()!=Ok(true){self.report_ended=true;}
   return None;
  }
  let mut bytes=[0u8;dwm_wire::FRAME_LEN];
  let n=self.report.read(&mut bytes);
  if n==0{self.report_ended=true;return None;}
  if n==libdunit::EAGAIN{return None;}
  if n<0||n as usize>bytes.len(){self.report_unreadable=true;return Some(dwm_policy::Event::Invalid);}
  Some(self.tracker.accept(&bytes[..n as usize]))
 }
 fn cancel(&mut self){
  if self.cancel_sent||self.report_ended{return;}
  let packet=dwm_wire::Frame::new(dwm_wire::CANCEL,self.tracker.ui_pid().unwrap_or(0),0,0,0).encode();
  let sent=self.report.send(&packet);
  if sent==packet.len() as isize{self.cancel_sent=true;log("WING-DWM-COHORT: cancel sent to actual DWM owner");}
  else if sent==libdunit::EPIPE||sent==libdunit::EBADF{self.report_ended=true;}
  else if sent!=libdunit::EAGAIN{log("WING-DWM-COHORT: cancel delivery failed; keeping DWM child ownership");}
 }
}

#[cfg(feature = "private-wing-dwm-cohort-fixture")]
fn path_present(path:&str)->bool{
 !matches!(fs::metadata(path),Err(Error(libdunit::ENOENT)))
}
#[cfg(feature = "private-wing-dwm-cohort-fixture")]
pub fn dwm_catalog_present()->bool{path_present(dwm_wire::CATALOG)}
#[cfg(feature = "private-wing-dwm-cohort-fixture")]
pub fn stock_gui_manifest_present()->bool{path_present("/system/services/gui-server.toml")}
#[cfg(feature = "private-wing-audio-fixture")]
pub fn audio_catalog_present()->bool{path_present(audio_wire::CATALOG)}

#[cfg(feature="private-wing-dwm-web-replacement")]
#[path="cohort_supervisor_replacement.rs"] mod replacement;

pub struct Supervisor {
 #[cfg(feature="private-wing-dwm-web-replacement")]
 replacement:Option<replacement::Replacement>,
 catalog:policy::Catalog, policy:policy::Policy,
 control:Endpoint, ui_control:Endpoint, ui_web:Endpoint, ui_net:Endpoint,
 web_ui:Endpoint, net_ui:Endpoint, web_net:Endpoint, net_web:Endpoint,
 ui:Option<OwnedChild>,web:Option<OwnedChild>,network:Option<OwnedChild>,
 #[cfg(feature = "private-wing-dwm-cohort-fixture")]
 dwm:Option<DwmOwner>,
 #[cfg(feature = "private-wing-dwm-cohort-fixture")]
 graceful:Option<graceful::GracefulRetirement>,
 #[cfg(feature = "private-wing-audio-fixture")]
 audio:Option<AudioOwner>,
 deadline:u64,terminal_reply:Option<[u8;policy::FRAME_LEN]>,terminal_sent:bool,failed_sent:bool,retire_started:Option<u64>,retire_timeout_reported:bool,done:bool,
}
impl Supervisor {
 pub fn load()->Option<Self>{
  #[cfg(feature = "private-wing-audio-fixture")]
  if audio_catalog_present(){log("WING-AUDIO: exact DWM owner required; no audio or private launch");return None;}
  #[cfg(feature="private-wing-scoped-pair-audio")]
  if !dwm_catalog_present(){log("WING-AUDIO: scoped pair requires sealed DWM owner; no private launch");return None;}
  let mut file=match fs::File::open(CATALOG){Ok(v)=>v,Err(_)=>return None};
  let mut bytes=[0u8;513];let mut len=0;
  loop{if len==bytes.len(){log("WING-COHORT: oversized sealed catalog; no launch");return None;}
   match file.read(&mut bytes[len..]){Ok(0)=>break,Ok(n)=>len+=n,Err(_)=>return None,}}
  if file.close().is_err(){return None;}
  let Ok(text)=core::str::from_utf8(&bytes[..len]) else{return None;};
  let Some(catalog)=policy::parse_catalog(text) else{log("WING-COHORT: invalid sealed catalog; no launch");return None;};
  if [&catalog.ui,&catalog.web,&catalog.network].iter().any(|path|static_role(path).is_err()){
   log("WING-COHORT: static sealed role closure required; no launch or grant");return None;
  }
  let root=dunit::env::var("DUNIT_NET_ROOT").ok().flatten().as_deref().and_then(parse_u32);
  if root.is_none_or(|x|x==0){log("WING-COHORT: no supervisor NetRoot; no launch");return None;}
  match Self::prepare(catalog){Ok(s)=>Some(s),Err(_)=>{log("WING-COHORT: preparation failed; no launch");None}}
 }
 // Both exact startup profiles allocate the same original graph before
 // spawning any child. Keep allocation/ownership in one owner initializer;
 // role-specific startup code still selects only its existing sealed ends.
 fn unlaunched(catalog:policy::Catalog)->Result<Self>{
  let [control,ui_control]=pair()?;let [ui_web,web_ui]=pair()?;let [ui_net,net_ui]=pair()?;let [web_net,net_web]=pair()?;
  Ok(Self{#[cfg(feature="private-wing-dwm-web-replacement")] replacement:None,catalog,policy:policy::Policy::new(),control,ui_control,ui_web,ui_net,web_ui,net_ui,web_net,net_web,
   ui:None,web:None,network:None,#[cfg(feature = "private-wing-dwm-cohort-fixture")] dwm:None,
   #[cfg(feature = "private-wing-dwm-cohort-fixture")] graceful:None,
   #[cfg(feature = "private-wing-audio-fixture")] audio:None,deadline:0,terminal_reply:None,
   terminal_sent:false,failed_sent:false,retire_started:None,retire_timeout_reported:false,done:false})
 }
 fn prepare(catalog:policy::Catalog)->Result<Self>{
  // Prepare all ownership state BEFORE real spawn, so a later close/send
  // failure cannot drop a live child. Only these three initial UI ends.
  let mut result=Self::unlaunched(catalog)?;
  result.deadline=now_ms()?.checked_add(SELECT_TIMEOUT_MS).ok_or(Error(libdunit::EIO))?;
  let child=spawn("UI",&result.catalog.ui,WingCohortLaunch::Ui([result.ui_control.fd()?,result.ui_web.fd()?,result.ui_net.fd()?]))?;
  result.ui=Some(child);
  if result.ui_control.close().is_err()||result.ui_web.close().is_err()||result.ui_net.close().is_err(){result.policy.retire(policy::PROTOCOL);}
  log("WING-COHORT: sealed UI started; awaits exact selection");Ok(result)
 }
 #[cfg(feature = "private-wing-dwm-cohort-fixture")]
 pub fn load_dwm()->Option<Self>{
  if path_present(CATALOG){log("WING-DWM-COHORT: both private catalogs present; no private launch or grant");return None;}
  let mut file=match fs::File::open(dwm_wire::CATALOG){Ok(v)=>v,Err(_)=>return None};
  let mut bytes=[0u8;513];let mut len=0;
  loop{if len==bytes.len(){log("WING-DWM-COHORT: oversized sealed catalog; no launch");return None;}
   match file.read(&mut bytes[len..]){Ok(0)=>break,Ok(n)=>len+=n,Err(_)=>return None,}}
  if file.close().is_err(){return None;}
  let Ok(text)=core::str::from_utf8(&bytes[..len]) else{return None;};
  if !dwm_policy::exact_catalog(text){log("WING-DWM-COHORT: invalid exact sealed catalog; no launch");return None;}
  if [dwm_wire::DWM,dwm_wire::UI,dwm_wire::WEB,dwm_wire::NETWORK].iter().any(|path|static_role(path).is_err()){
   log("WING-DWM-COHORT: static sealed DWM and three role closures required; no launch or grant");return None;
  }
  let Some(root)=dunit::env::var("DUNIT_NET_ROOT").ok().flatten().as_deref().and_then(parse_u32).filter(|x|*x!=0) else{
   log("WING-DWM-COHORT: no supervisor NetRoot; no launch");return None;
  };
  if libdunit::handle_rights(root)!=libdunit::RIGHT_NET_CONTROL as isize
      ||libdunit::process_launch_state_v1()!=libdunit::PROCESS_LAUNCH_DENIED as isize{
   log("WING-DWM-COHORT: existing boot supervisor authority precheck refused; no launch");return None;
  }
  let mut msg=String::from("WING-DWM-COHORT: actual boot supervisor pid=");push_u32(&mut msg,dunit::process::id());msg.push_str("; native NET_CONTROL handle verified");log(&msg);
  let catalog=policy::Catalog{ui:String::from(dwm_wire::UI),web:String::from(dwm_wire::WEB),network:String::from(dwm_wire::NETWORK)};
  #[cfg(feature = "private-wing-audio-fixture")]
  let audio_requested=if audio_catalog_present(){
   #[cfg(feature="private-wing-scoped-pair-audio")]
   let match_catalog=audio_wire::exact_pair_catalog;
   #[cfg(not(feature="private-wing-scoped-pair-audio"))]
   let match_catalog=audio_wire::exact_catalog;
   if !libdunit::read_binary_checked(audio_wire::CATALOG,512).ok().is_some_and(|b|match_catalog(&b))
       ||static_role(audio_wire::SERVICE).is_err(){
    log("WING-AUDIO: exact separate catalog and static service required; no private launch or grant");return None;
   }
   true
  }else{false};
  match Self::prepare_dwm(catalog,#[cfg(feature = "private-wing-audio-fixture")] audio_requested){Ok(s)=>Some(s),Err(error)=>{
   let mut msg=String::from("WING-DWM-COHORT: preparation failed rc=");push_i32(&mut msg,i32::try_from(error.0).unwrap_or(libdunit::EIO as i32));msg.push_str("; no launch");log(&msg);None
  }}
 }
 #[cfg(feature = "private-wing-dwm-cohort-fixture")]
 fn prepare_dwm(catalog:policy::Catalog,#[cfg(feature = "private-wing-audio-fixture")] audio_requested:bool)->Result<Self>{
  let mut result=Self::unlaunched(catalog)?;
  let [report,passed_report]=pair()?;
  #[cfg(feature="private-wing-dwm-web-replacement")]
  {result.replacement=Some(replacement::Replacement::prepare()?);}
  #[cfg(all(feature="private-wing-audio-fixture",not(feature="private-wing-scoped-pair-audio")))]
  if audio_requested{result.audio=Some(AudioOwner::prepare()?);}
  #[cfg(feature="private-wing-scoped-pair-audio")]
  if !audio_requested{return Err(Error(libdunit::EACCES));}
  // Preserve the DWM-ready deadline from completion of all original
  // ownership allocation, including its dedicated report pair.
  result.deadline=now_ms()?.checked_add(DWM_READY_TIMEOUT_MS).ok_or(Error(libdunit::EIO))?;
  let child=spawn("DWM",dwm_wire::DWM,WingCohortLaunch::Dwm([result.ui_control.fd()?,result.ui_web.fd()?,result.ui_net.fd()?,passed_report.fd()?,
   #[cfg(feature="private-wing-dwm-web-replacement")] result.replacement.as_ref().unwrap().ui()?]))?;
  let pid=child.id();
  // Retain the actual DWM child plus both report owners before any later
  // fallible cleanup. The parent never gets a Child for the UI grandchild.
  result.dwm=Some(DwmOwner::new(child,report,passed_report));
  let mut close_failed=false;
  #[cfg(feature="private-wing-dwm-web-replacement")]
  if result.replacement.as_mut().unwrap().close_ui().is_err(){close_failed=true;}
  for ep in [&mut result.ui_control,&mut result.ui_web,&mut result.ui_net,&mut result.dwm.as_mut().unwrap().passed_report] {
   if ep.close().is_err(){close_failed=true;}
  }
  if close_failed{result.policy.retire(policy::PROTOCOL);}
  let mut msg=String::from("WING-DWM-COHORT: actual sealed DWM child started pid=");push_u32(&mut msg,pid);msg.push_str("; no network grant; awaiting authenticated READY");log(&msg);
  Ok(result)
 }
 #[cfg(feature = "private-wing-dwm-cohort-fixture")]
 fn dwm_reports(&mut self,now:u64){
  let Some(owner)=self.dwm.as_mut() else{return;};
  if matches!(self.policy.phase,policy::Phase::Retiring|policy::Phase::Reaped){owner.tracker.close_selection();}
  for _ in 0..8 {
   let Some(event)=owner.read_report() else{break;};
   let active=!matches!(self.policy.phase,policy::Phase::Retiring|policy::Phase::Reaped);
   match event {
    dwm_policy::Event::Ready=>{
     if active{self.deadline=now.saturating_add(DWM_LAUNCH_TIMEOUT_MS);}
     if active{log("WING-DWM-COHORT: authenticated DWM READY; awaits one selected launch");}
     else{log("WING-DWM-COHORT: late DWM READY during retirement; selection denied");}
    },
    dwm_policy::Event::Spawned(pid)=>{
     if active{self.deadline=now.saturating_add(DWM_BOOTSTRAP_TIMEOUT_MS);}
     let mut msg=String::from("WING-DWM-COHORT: authenticated actual DWM-owned UI child pid=");push_u32(&mut msg,pid);log(&msg);
    },
    dwm_policy::Event::Bootstrapped(pid)=>{
     if active{self.deadline=now.saturating_add(SELECT_TIMEOUT_MS);}
     let mut msg=String::from("WING-DWM-COHORT: authenticated DWM Bootstrap sent and registered UI pid=");push_u32(&mut msg,pid);if active{msg.push_str("; SELECT permitted only now");}else{msg.push_str("; late during retirement; selection denied");}log(&msg);
    },
    dwm_policy::Event::Reaped{pid,kind,code}=>{
     let mut msg=String::from("WING-DWM-COHORT: authenticated actual DWM UI reap pid=");push_u32(&mut msg,pid);msg.push_str(" kind=");push_i32(&mut msg,kind);msg.push_str(" code=");push_i32(&mut msg,code);msg.push_str("; window and connection closed");log(&msg);
     if active{self.policy.retire(policy::MEMBER_EXIT);}
    },
    dwm_policy::Event::FailedNoUi(code)=>{
     let mut msg=String::from("WING-DWM-COHORT: DWM reports no UI child; failure code=");push_i32(&mut msg,code);log(&msg);self.policy.retire(policy::SPAWN);
    },
    dwm_policy::Event::FailedOwned{pid,code}=>{
     let mut msg=String::from("WING-DWM-COHORT: DWM reports UI launch/Bootstrap failure pid=");push_u32(&mut msg,pid);msg.push_str(" code=");push_i32(&mut msg,code);log(&msg);self.policy.retire(policy::SPAWN);
    },
    dwm_policy::Event::Invalid=>{log("WING-DWM-COHORT: malformed, duplicate or wrong-owner report; no further selection");self.policy.retire(policy::PROTOCOL);},
   }
  }
  // Drain report first, so an exiting DWM may still have queued its real
  // final reap. PID1 waits on only its actual DWM Child, never the UI PID.
  match owner.child.observe(){
   Ok(true)=>{if !owner.tracker.finished(){self.policy.retire(policy::MEMBER_EXIT);}},
   Ok(false)=>{},
   Err(_)=>{self.policy.retire(policy::MEMBER_EXIT);if !owner.wait_failed{log("WING-DWM-COHORT: actual DWM wait error; preserving child owner");}owner.wait_failed=true;},
  }
  if owner.report_ended&&!owner.tracker.finished(){self.policy.retire(policy::PROTOCOL);}
 }
 fn launch(&mut self,ids:policy::Ids)->Result<()> {
  #[cfg(feature = "private-wing-dwm-cohort-fixture")]
  if self.dwm.as_ref().is_some_and(|d|!d.tracker.ready_for_select()||d.report_ended||d.child.reaped){return Err(Error(libdunit::EACCES));}
  let root=dunit::env::var("DUNIT_NET_ROOT")?.as_deref().and_then(parse_u32).filter(|x|*x!=0).ok_or(Error(libdunit::EACCES))?;
  #[cfg(feature="private-wing-scoped-pair-audio")]
  {
   if self.audio.is_some()||self.replacement.is_none()||self.dwm.is_none(){return Err(Error(libdunit::EACCES));}
   self.audio=Some(AudioOwner::prepare_pair()?);
  }
  let original=WingCohortLaunch::Web{core_id:ids.web,peer_core_id:ids.network,fds:[self.web_ui.fd()?,self.web_net.fd()?]};
  #[cfg(feature = "private-wing-audio-fixture")]
  let original=if let Some(audio)=self.audio.as_mut(){
   audio.start()?;
   WingCohortLaunch::WebWithAudio{core_id:ids.web,peer_core_id:ids.network,
    fds:[self.web_ui.fd()?,self.web_net.fd()?,audio.web_end.fd()?]}
  }else{original};
  let web=spawn("Web",&self.catalog.web,original)?;
  self.web=Some(web);self.web_ui.close()?;self.web_net.close()?;
  #[cfg(feature = "private-wing-audio-fixture")]
  if let Some(audio)=self.audio.as_mut(){audio.web_end.close()?;log("WING-AUDIO: actual fixed service and Web children own distinct local peers; no audio grant to other roles");}
  let ordinary=WingCohortLaunch::Network{core_id:ids.network,peer_core_id:ids.web,fds:[self.net_ui.fd()?,self.net_web.fd()?]};
  #[cfg(feature="private-wing-dwm-web-replacement")]
  let ordinary=match &self.replacement {
   Some(r)=>WingCohortLaunch::NetworkWithReserve{core_id:ids.network,peer_core_id:ids.web,fds:[self.net_ui.fd()?,self.net_web.fd()?,r.network()?]},
   None=>ordinary,
  };
  let network=spawn("Network",&self.catalog.network,ordinary)?;
  let network_pid=network.id();self.network=Some(network);self.net_ui.close()?;self.net_web.close()?;
  #[cfg(feature="private-wing-dwm-web-replacement")]
  if let Some(r)=self.replacement.as_mut(){r.close_network()?;}
  #[cfg(feature = "private-wing-dwm-cohort-fixture")]
  if self.dwm.is_some(){
   // Both real children now exist, but granting must still fail closed if
   // the authenticated owner retired/died while these static ELFs loaded.
   // Keep the actual Child objects for retirement even when refusing grant.
   let now=now_ms()?;
   if now>=self.deadline{self.policy.retire(policy::TIMEOUT);}
   self.dwm_reports(now);
   let owner=self.dwm.as_ref().unwrap();
   if self.policy.phase!=policy::Phase::Starting||!owner.tracker.ready_for_select()
       ||owner.report_ended||owner.child.reaped||owner.report.peer_open()!=Ok(true)
       ||self.control.peer_open()!=Ok(true){
    self.policy.retire(policy::PROTOCOL);
    log("WING-DWM-COHORT: owner no longer live/admitted at grant gate; retiring auxiliary children without grant");
    return Err(Error(libdunit::EACCES));
   }
   // A selected UI may have queued a RETIRE while the real static children
   // were loading, without closing its endpoint. The original SELECT was
   // already consumed. A single bounded nonblocking read catches actual
   // queued cancellation, duplicate/malformed data, or EOF before granting.
   let mut pending=[0u8;policy::FRAME_LEN];let n=self.control.read(&mut pending);
   if n!=libdunit::EAGAIN{
    if n==pending.len() as isize{let _=self.policy.control(&pending);}
    else{self.policy.retire(policy::PROTOCOL);}
    log("WING-DWM-COHORT: control cancellation or malformed packet queued at grant gate; retiring auxiliary children without grant");
    // Deliberate RETIRE keeps status 0. Caller must not turn it into SPAWN
    // failure merely because the requested grant was intentionally refused.
    return Ok(());
   }
  }
  let grant=libdunit::net_connect_grant(root,network_pid,policy::SCOPE_TCP_DNS);
  let Some(grant)=u32::try_from(grant).ok().filter(|x|*x!=0) else{self.policy.retire(policy::GRANT);return Err(Error(libdunit::EACCES));};
  if libdunit::ipc_send(network_pid,&grant.to_le_bytes())!=4{self.policy.retire(policy::GRANT);return Err(Error(libdunit::EIO));}
  self.policy.children_spawned(self.web.as_ref().unwrap().id(),network_pid);
  self.deadline=now_ms()?.checked_add(GRANT_TIMEOUT_MS).ok_or(Error(libdunit::EIO))?;
  log("WING-COHORT: two actual auxiliary children started; scope=2 delivered only to NetworkProcess role");Ok(())
 }
 fn action(&mut self,action:policy::Action){match action{
  policy::Action::Launch(ids)=>{if self.launch(ids).is_err(){self.policy.retire(policy::SPAWN);log("WING-COHORT: partial launch or grant failure; retiring");}},
  policy::Action::SendStarted(reply)=>{
   if self.control.send(&reply)!=reply.len() as isize{self.policy.retire(policy::PROTOCOL);}
   else{log("WING-COHORT: authentic Network role ACK; selected children ready");}
  },
  policy::Action::Retire(_)|policy::Action::Ignore=>{},
 }}
 fn member_exit(&mut self)->bool {
  for child in [&mut self.ui,&mut self.web,&mut self.network].into_iter().flatten(){match child.observe(){Ok(true)|Err(_)=>return true,Ok(false)=>{}}}false
 }
 fn ack(&mut self){
  // Existing authenticated sender IPC is ONLY for the network grant ACK. No
  // other sender can select a role, grant rights, transfer an endpoint or
  // advance this state. Bound work per supervisor step.
  for _ in 0..4{
   let mut b=[0u8;256];let (mut sender,mut attachment)=(0,0);
   let n=libdunit::ipc_recv_handle(&mut b,&mut sender,&mut attachment);if n==libdunit::EAGAIN{break;}if n<0{break;}
   if attachment!=0{let _=libdunit::handle_close(attachment);}
   if n as usize<=b.len(){let action=self.policy.grant_ack(sender,attachment!=0,&b[..n as usize]);self.action(action);}
  }
 }
 #[cfg(feature = "private-wing-dwm-cohort-fixture")]
 fn graceful_owner_live(&self)->bool{
  self.dwm.as_ref().is_some_and(|owner|owner.tracker.ready_for_select()
   && !owner.child.reaped&&!owner.report_ended&&!owner.report_unreadable&&!owner.wait_failed
   && owner.report.peer_open()==Ok(true)&&self.control.peer_open()==Ok(true))
 }
 #[cfg(feature = "private-wing-dwm-cohort-fixture")]
 fn begin_graceful(&mut self,packet:&[u8],now:u64){
  // Latch the preexisting phase before draining anything: a queued grant
  // ACK may not retroactively legitimize a premature graceful request.
  if self.policy.phase!=policy::Phase::Running||self.dwm.is_none()||self.graceful.is_some(){
   self.policy.retire(policy::PROTOCOL);log("WING-DWM-COHORT: premature or duplicate graceful retirement refused");return;
  }
  // Ordinary/old direct path never calls this. Reobserve both real children
  // and actual DWM/report/control immediately before acknowledging grace.
  self.dwm_reports(now);self.ack();
  let both_live=matches!(self.web.as_mut().map(OwnedChild::graceful_observation),Some(graceful::Observation::Live))
     && matches!(self.network.as_mut().map(OwnedChild::graceful_observation),Some(graceful::Observation::Live));
  let running=self.policy.phase==policy::Phase::Running&&self.dwm.is_some()&&self.graceful.is_none();
  let Some(ids)=self.policy.ids else{self.policy.retire(policy::PROTOCOL);return;};
  let actual_ids=self.web.as_ref().is_some_and(|c|c.id()==self.policy.web_pid)
    &&self.network.as_ref().is_some_and(|c|c.id()==self.policy.network_pid);
  let state=match graceful::GracefulRetirement::begin(packet,ids,self.policy.web_pid,self.policy.network_pid,
      running,self.graceful_owner_live(),both_live&&actual_ids,now){
   Ok(v)=>v,Err(reason)=>{self.policy.retire(reason);log("WING-DWM-COHORT: graceful retirement admission refused; canceling actual roles");return;}
  };
  let checked_now=now_ms().unwrap_or(u64::MAX);
  if let graceful::Decision::Abort(reason)=state.check(checked_now,self.graceful_owner_live(),true,graceful::Observation::Live,graceful::Observation::Live){
   self.policy.retire(reason);return;
  }
  #[cfg(feature="private-wing-scoped-pair-audio")]
  {
   // Graceful admission consumes the unused future client before READY. The
   // sole audio service can then see real EOF on *both* peers; no synthetic
   // ACK or kill substitutes for its actual wait status.
   let Some(audio)=self.audio.as_mut() else {self.policy.retire(policy::PROTOCOL);return;};
   if audio.reserve[1].close().is_err(){self.policy.retire(policy::PROTOCOL);return;}
  }
  let ready=state.ready_packet();self.graceful=Some(state);
  if self.control.send(&ready)!=ready.len() as isize{
   self.policy.retire(policy::PROTOCOL);log("WING-DWM-COHORT: graceful READY delivery failed; canceling actual roles");return;
  }
  log("WING-DWM-COHORT: authenticated graceful retirement admitted; actual children live; bounded READY sent");
 }
 #[cfg(feature = "private-wing-dwm-cohort-fixture")]
 fn step_graceful(&mut self,now:u64){
  // Any additional UI control packet or EOF during the one-shot graceful
  // phase is a nonzero abort; RETIRE still cancels immediately, never turns
  // forced cleanup into a clean graceful receipt. Existing Net grant ACK
  // receiver remains active to reject duplicates on its actual sender.
  let mut packet=[0u8;policy::FRAME_LEN];let quiet=self.control.read(&mut packet)==libdunit::EAGAIN;
  self.ack();
  if self.policy.phase!=policy::Phase::Running {self.graceful=None;self.retire(now);return;}
  let web=self.web.as_mut().map_or(graceful::Observation::WaitError,OwnedChild::graceful_observation);
  let network=self.network.as_mut().map_or(graceful::Observation::WaitError,OwnedChild::graceful_observation);
  // Recheck actual DWM/control after polling real waits. Expiry never extends.
  let checked_now=match now_ms(){Ok(v)=>v,Err(_)=>u64::MAX};
  self.dwm_reports(checked_now);
  if self.policy.phase!=policy::Phase::Running{self.graceful=None;self.retire(checked_now);return;}
  let state=self.graceful.as_ref().unwrap();
  match state.check(checked_now,self.graceful_owner_live(),quiet,web,network){
   graceful::Decision::Wait=>{},
   graceful::Decision::Abort(reason)=>{
    self.graceful=None;self.policy.retire(reason);
    log("WING-DWM-COHORT: graceful retirement failed; canceling remaining actual roles");self.retire(checked_now);
   },
   graceful::Decision::ReportClean=>{
    #[cfg(feature = "private-wing-audio-fixture")]
    if let Some(audio)=self.audio.as_mut(){
     match audio.graceful_observation(){
      graceful::Observation::Live=>return, // same bounded graceful deadline
      graceful::Observation::Exited{kind:0,code:0}=>{},
      _=>{self.graceful=None;self.policy.retire(policy::MEMBER_EXIT);self.retire(checked_now);return;},
     }
    }
    // Catch a real abort queued during the last owner/child observations as
    // well. No claim of atomic liveness; only a quiet live control and
    // successful exact send can publish the clean receipt.
    let mut last=[0u8;policy::FRAME_LEN];
    let last_quiet=self.control.read(&mut last)==libdunit::EAGAIN;
    if let graceful::Decision::Abort(reason)=state.check(now_ms().unwrap_or(u64::MAX),self.graceful_owner_live(),last_quiet,web,network){
     self.graceful=None;self.policy.retire(reason);self.retire(checked_now);return;
    }
    let retired=state.retired_packet();let sent=self.control.send(&retired);
    if sent==libdunit::EAGAIN{return;} // retry within same absolute deadline
    self.graceful=None;
    if sent!=retired.len() as isize{
     self.policy.retire(policy::PROTOCOL);log("WING-DWM-COHORT: clean RETIRED delivery failed; closing actual owners without success receipt");self.retire(checked_now);return;
    }
    // Both actual WaitStatus kinds/codes are zero and the exact authenticated
    // control receipt was accepted. Existing cleanup sees real reaped workers
    // and does not kill/re-send. DWM independently owns the UI's actual reap.
    self.policy.retire(0);self.terminal_reply=self.policy.reaped();self.terminal_sent=true;
    self.deadline=checked_now.saturating_add(UI_EXIT_GRACE_MS);
    log("WING-DWM-COHORT: graceful actual Web and Network reaps kind=0 code=0; authenticated RETIRED sent");
    self.retire(checked_now);
   },
  }
 }
 fn retire(&mut self,now:u64){
  #[cfg(feature = "private-wing-dwm-cohort-fixture")]
  {self.graceful=None;}
  let started=*self.retire_started.get_or_insert(now);
  if !self.retire_timeout_reported && now.saturating_sub(started)>=RETIRE_TIMEOUT_MS {
   self.retire_timeout_reported=true;
   log("WING-COHORT: retirement deadline exceeded; retaining actual child ownership for cleanup");
  }
  if !self.failed_sent && self.policy.status!=0 {
   let packet=policy::reply(policy::FAILED,self.policy.ids,0,0,self.policy.status);
   let n=self.control.send(&packet);
   if n==packet.len() as isize||n==libdunit::EPIPE||n==libdunit::EBADF{self.failed_sent=true;}
  }
  for ep in [&mut self.ui_control,&mut self.ui_web,&mut self.ui_net,&mut self.web_ui,&mut self.net_ui,&mut self.web_net,&mut self.net_web]{cleanup_endpoint(ep);}
  #[cfg(feature = "private-wing-dwm-cohort-fixture")]
  if let Some(owner)=self.dwm.as_mut(){
   owner.tracker.close_selection();
   cleanup_endpoint(&mut owner.passed_report);
   if (!owner.tracker.bootstrap_reported()||owner.report_unreadable||owner.wait_failed)&&!owner.tracker.finished(){owner.cancel();}
  }
  let mut workers_done=true;for child in [&mut self.web,&mut self.network].into_iter().flatten(){if !child.retire().unwrap_or(false){workers_done=false;}}
  #[cfg(feature = "private-wing-audio-fixture")]
  if let Some(audio)=self.audio.as_mut(){workers_done&=audio.retire();}
  #[cfg(feature="private-wing-dwm-web-replacement")]
  if let Some(r)=self.replacement.as_mut(){workers_done &= r.retire();}
  if !workers_done{return;}
  if self.terminal_reply.is_none(){self.terminal_reply=self.policy.reaped();self.deadline=now.saturating_add(UI_EXIT_GRACE_MS);}
  if !self.terminal_sent {
   if let Some(packet)=self.terminal_reply.as_ref(){let n=self.control.send(packet);if n==packet.len() as isize||n==libdunit::EPIPE||n==libdunit::EBADF{self.terminal_sent=true;}}
  }
  #[cfg(feature = "private-wing-dwm-cohort-fixture")]
  if let Some(owner)=self.dwm.as_mut(){
   if !owner.tracker.finished()&&!owner.report_ended&&!owner.child.reaped{
    // Give the genuine UI the existing auxiliary-retired reply and grace.
    // A report failure before Bootstrap is canceled promptly above.
    if now>=self.deadline||owner.report_unreadable||owner.wait_failed{owner.cancel();cleanup_endpoint(&mut self.control);}
    return;
   }
   cleanup_endpoint(&mut self.control);cleanup_endpoint(&mut owner.report);cleanup_endpoint(&mut owner.passed_report);
   if self.control.0.is_none()&&owner.report.0.is_none()&&owner.passed_report.0.is_none()
     &&[&self.ui_control,&self.ui_web,&self.ui_net,&self.web_ui,&self.net_ui,&self.web_net,&self.net_web].iter().all(|e|e.0.is_none()){
    let aux=u32::from(self.web.is_some())+u32::from(self.network.is_some());
    #[cfg(feature="private-wing-dwm-web-replacement")]
    let aux=aux+self.replacement.as_ref().map_or(0,replacement::Replacement::extra_reaped);
    #[cfg(feature="private-wing-scoped-pair-audio")]
    let aux=aux+u32::from(self.audio.as_ref().and_then(|a|a.child.as_ref()).is_some_and(|c|c.reaped));
    if owner.tracker.ui_reaped(){
     let mut msg=String::from("WING-COHORT: reaped actual roles=");push_u32(&mut msg,1+aux);msg.push_str("; private endpoints closed (UI actual DWM reap report)");log(&msg);
    }else if owner.tracker.no_ui(){
     let mut msg=String::from("WING-DWM-COHORT: DWM confirmed no UI child; reaped actual auxiliaries=");push_u32(&mut msg,aux);msg.push_str("; private endpoints closed");log(&msg);
    }else{
     let mut msg=String::from("WING-DWM-COHORT: UI reap unconfirmed; reaped actual auxiliaries=");push_u32(&mut msg,aux);msg.push_str("; private endpoints closed");log(&msg);
    }
    self.done=true;
   }
   return;
  }
  if let Some(ui)=self.ui.as_mut(){
   if !ui.observe().unwrap_or(false){if now<self.deadline{return;}if !ui.retire().unwrap_or(false){return;}}
  }
  cleanup_endpoint(&mut self.control);
  if self.control.0.is_none()&&[&self.ui_control,&self.ui_web,&self.ui_net,&self.web_ui,&self.net_ui,&self.web_net,&self.net_web].iter().all(|e|e.0.is_none()){
   self.done=true;let mut msg=String::from("WING-COHORT: reaped actual roles=");push_u32(&mut msg,u32::from(self.ui.is_some())+u32::from(self.web.is_some())+u32::from(self.network.is_some()));msg.push_str("; private endpoints closed");log(&msg);
  }
 }
 pub fn step(&mut self){
  if self.done{
   #[cfg(feature = "private-wing-dwm-cohort-fixture")]
   if let Some(owner)=self.dwm.as_mut(){let _=owner.child.observe();}
   return;
  }
  let now=match now_ms(){Ok(v)=>v,Err(_)=>{self.policy.retire(policy::TIMEOUT);u64::MAX}};
  #[cfg(feature = "private-wing-dwm-cohort-fixture")]
  {
   // A late READY/SPAWNED/BOOTSTRAPPED packet may describe actual owners for
   // cleanup, but may never extend an expired launch/selection deadline.
   if self.dwm.is_some()&&!matches!(self.policy.phase,policy::Phase::Running|policy::Phase::Retiring|policy::Phase::Reaped)&&now>=self.deadline{
    self.policy.retire(policy::TIMEOUT);
    log("WING-DWM-COHORT: phase deadline expired; selection permanently closed");
   }
   self.dwm_reports(now);
  }
  if matches!(self.policy.phase,policy::Phase::Retiring|policy::Phase::Reaped){self.retire(now);return;}
  #[cfg(feature = "private-wing-dwm-cohort-fixture")]
  if self.graceful.is_some(){self.step_graceful(now);return;}
  #[cfg(feature = "private-wing-audio-fixture")]
  if let Some(audio)=self.audio.as_mut(){audio.observe();}
  #[cfg(feature="private-wing-dwm-web-replacement")]
  if self.replacement.as_ref().is_some_and(replacement::Replacement::in_transition){
   if let Err(reason)=self.poll_replacement(){self.policy.retire(reason);self.retire(now);}return;
  }
  if self.member_exit(){self.policy.retire(policy::MEMBER_EXIT);self.retire(now);return;}
  if !matches!(self.policy.phase,policy::Phase::Running)&&now>=self.deadline{self.policy.retire(policy::TIMEOUT);self.retire(now);return;}
  #[cfg(feature = "private-wing-dwm-cohort-fixture")]
  if self.dwm.as_ref().is_some_and(|d|!d.tracker.ready_for_select()){
   // Bootstrap and report are separate authenticated channels. Never consume
   // a queued SELECT until the exact DWM owner has registered and reported
   // the actual UI Bootstrap. Inspect only native peer-open metadata meanwhile.
   if self.control.peer_open()!=Ok(true){self.policy.retire(policy::PROTOCOL);self.retire(now);}
   return;
  }
  // No blocking waits on private packets. EOF or oversized/malformed packet
  // fails closed and cannot be interpreted as a role launch.
  let mut b=[0u8;policy::FRAME_LEN];let n=self.control.read(&mut b);
  if n==0{self.policy.retire(policy::PROTOCOL);}
  else if n!=libdunit::EAGAIN{if n!=b.len() as isize{self.policy.retire(policy::PROTOCOL);}else{
   #[cfg(feature = "private-wing-dwm-cohort-fixture")]
   if self.dwm.is_some()&&graceful::is_graceful_request(&b){self.begin_graceful(&b,now);return;}
   #[cfg(feature="private-wing-dwm-web-replacement")]
   if self.replacement.is_some() && super::cohort_replacement_policy::is_request(&b){
    if let Err(reason)=self.begin_replacement(&b,now){self.policy.retire(reason);self.retire(now);}return;
   }
   let action=self.policy.control(&b);self.action(action);
  }}
  if matches!(self.policy.phase,policy::Phase::AwaitGrant|policy::Phase::Running){self.ack();}
 }
}
