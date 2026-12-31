//! Narrow opt-in PID 1 supervisor for a single sealed Wing cohort. Existing
//! local pairs + explicit initial dup and existing direct-child grant only.
//! No ordinary service launch path, public registry or transferable authority.
use super::{cohort_policy as policy,log,parse_u32,push_u32,push_i32};
use alloc::{string::{String,ToString},vec::Vec};
use dunit::{fs,io::Read,process::Child,Error,Result};
use libdunit::process::SpawnAction;

const CATALOG:&str="/system/boot-services/native-wing-cohort.conf";
const SELECT_TIMEOUT_MS:u64=30_000;
const GRANT_TIMEOUT_MS:u64=20_000;
const UI_EXIT_GRACE_MS:u64=5_000;
const RETIRE_TIMEOUT_MS:u64=15_000;
const PRIVATE_FLAGS:usize=64|128;
const CLEAN_ENV:[&str;3]=["DUNIT_NET_ROOT=","DUNIT_NET_SUPERVISOR=","DUNIT_NET_COUNT="];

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
}
impl Drop for Endpoint{fn drop(&mut self){let _=self.close();}}
fn pair()->Result<[Endpoint;2]>{
 let mut fds=[u32::MAX;2];let result=libdunit::syscall6(libdunit::SYSCALL_LOCAL_SOCKET_PAIR,PRIVATE_FLAGS,fds.as_mut_ptr() as usize,0,0,0,0);
 if result<0{return Err(Error(result));}
 let [a,b]=fds;let ends=[Endpoint::new(a),Endpoint::new(b)];
 if result!=0||a==b||fds.iter().any(|&v|v<3||v==u32::MAX||matches!(v,20|21|22)){return Err(Error(libdunit::EIO));}
 Ok(ends)
}
struct OwnedChild{child:Child,role:&'static str,reaped:bool,kill_sent:bool}
impl OwnedChild {
 fn new(child:Child,role:&'static str)->Self{Self{child,role,reaped:false,kill_sent:false}}
 fn id(&self)->u32{self.child.id()}
 fn observe(&mut self)->Result<bool>{if self.reaped{return Ok(true);}if let Some(status)=self.child.try_wait()?{self.reaped=true;let mut msg=String::from("WING-COHORT: reaped role=");msg.push_str(self.role);msg.push_str(" kind=");push_i32(&mut msg,status.kind());msg.push_str(" code=");push_i32(&mut msg,status.raw_code());log(&msg);}Ok(self.reaped)}
 fn retire(&mut self)->Result<bool>{if self.observe()?{return Ok(true);}if !self.kill_sent {self.child.kill()?;self.kill_sent=true;}self.observe()}
}
fn spawn(role:&'static str,path:&str,args:&[&str],env:&[&str],fds:&[(&Endpoint,u32)])->Result<OwnedChild>{
 // Actual owner-bound pairs are CLOEXEC. Refuse any other ambient
 // non-stdio descriptor before spawning a privileged-profile child.
 // Native fcntl command 0 returns descriptor CLOEXEC bit (not POSIX cmd 1).
 for fd in 3..1024 {
  match libdunit::syscall3(libdunit::SYSCALL_FCNTL,fd,0,0){libdunit::EBADF|1=>{},_=>return Err(Error(libdunit::EACCES))}
 }
 let mut actions=Vec::new();for (endpoint,dst) in fds{actions.push(SpawnAction::Dup{src:endpoint.fd()?,dst:*dst});}
 // Only typed private endpoints were created here and each is CLOEXEC in
 // inherited snapshots; explicit Dup actions preserve only the selected ends.
 Ok(OwnedChild::new(Child::spawn_with_actions(path,args,env,&actions)?,role))
}
fn cleanup_endpoint(endpoint:&mut Endpoint){if endpoint.close().is_err(){log("WING-COHORT: endpoint close failed; retaining owner for retry");}}

pub struct Supervisor {
 catalog:policy::Catalog, policy:policy::Policy,
 control:Endpoint, ui_control:Endpoint, ui_web:Endpoint, ui_net:Endpoint,
 web_ui:Endpoint, net_ui:Endpoint, web_net:Endpoint, net_web:Endpoint,
 ui:Option<OwnedChild>,web:Option<OwnedChild>,network:Option<OwnedChild>,
 deadline:u64,terminal_reply:Option<[u8;policy::FRAME_LEN]>,terminal_sent:bool,failed_sent:bool,retire_started:Option<u64>,retire_timeout_reported:bool,done:bool,
}
impl Supervisor {
 pub fn load()->Option<Self>{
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
 fn prepare(catalog:policy::Catalog)->Result<Self>{
  let [control,ui_control]=pair()?;let [ui_web,web_ui]=pair()?;let [ui_net,net_ui]=pair()?;let [web_net,net_web]=pair()?;
  let deadline=now_ms()?.checked_add(SELECT_TIMEOUT_MS).ok_or(Error(libdunit::EIO))?;
  // Prepare all ownership state BEFORE real spawn, so a later close/send
  // failure cannot drop a live child. Only these three initial UIs ends.
  let mut result=Self{catalog,policy:policy::Policy::new(),control,ui_control,ui_web,ui_net,web_ui,net_ui,web_net,net_web,ui:None,web:None,network:None,deadline,terminal_reply:None,terminal_sent:false,failed_sent:false,retire_started:None,retire_timeout_reported:false,done:false};
  let child=spawn("UI",&result.catalog.ui,&[&result.catalog.ui,"--dunit-private-cohort"],&CLEAN_ENV,&[(&result.ui_control,policy::CONTROL_FD),(&result.ui_web,policy::UI_WEB_FD),(&result.ui_net,policy::UI_NETWORK_FD)])?;
  result.ui=Some(child);
  if result.ui_control.close().is_err()||result.ui_web.close().is_err()||result.ui_net.close().is_err(){result.policy.retire(policy::PROTOCOL);}
  log("WING-COHORT: sealed UI started; awaits exact selection");Ok(result)
 }
 fn launch(&mut self,ids:policy::Ids)->Result<()> {
  let root=dunit::env::var("DUNIT_NET_ROOT")?.as_deref().and_then(parse_u32).filter(|x|*x!=0).ok_or(Error(libdunit::EACCES))?;
  let web_id=ids.web.to_string();let net_id=ids.network.to_string();
  let web=spawn("Web",&self.catalog.web,&[&self.catalog.web,&web_id,"20"],&CLEAN_ENV,&[(&self.web_ui,policy::CHILD_UI_FD),(&self.web_net,policy::CHILD_DATA_FD)])?;
  self.web=Some(web);self.web_ui.close()?;self.web_net.close()?;
  let mut supervisor=String::from("DUNIT_NET_SUPERVISOR=");push_u32(&mut supervisor,dunit::process::id());
  let network=spawn("Network",&self.catalog.network,&[&self.catalog.network,&net_id,"20"],&["DUNIT_NET_ROOT=",&supervisor,"DUNIT_NET_COUNT=1"],&[(&self.net_ui,policy::CHILD_UI_FD),(&self.net_web,policy::CHILD_DATA_FD)])?;
  let network_pid=network.id();self.network=Some(network);self.net_ui.close()?;self.net_web.close()?;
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
 fn retire(&mut self,now:u64){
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
  let mut workers_done=true;for child in [&mut self.web,&mut self.network].into_iter().flatten(){if !child.retire().unwrap_or(false){workers_done=false;}}
  if !workers_done{return;}
  if self.terminal_reply.is_none(){self.terminal_reply=self.policy.reaped();self.deadline=now.saturating_add(UI_EXIT_GRACE_MS);}
  if !self.terminal_sent {
   if let Some(packet)=self.terminal_reply.as_ref(){let n=self.control.send(packet);if n==packet.len() as isize||n==libdunit::EPIPE||n==libdunit::EBADF{self.terminal_sent=true;}}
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
  if self.done{return;}
  let now=match now_ms(){Ok(v)=>v,Err(_)=>{self.policy.retire(policy::TIMEOUT);u64::MAX}};
  if matches!(self.policy.phase,policy::Phase::Retiring|policy::Phase::Reaped){self.retire(now);return;}
  if self.member_exit(){self.policy.retire(policy::MEMBER_EXIT);self.retire(now);return;}
  if !matches!(self.policy.phase,policy::Phase::Running)&&now>=self.deadline{self.policy.retire(policy::TIMEOUT);self.retire(now);return;}
  // No blocking waits on private packets. EOF or oversized/malformed packet
  // fails closed and cannot be interpreted as a role launch.
  let mut b=[0u8;policy::FRAME_LEN];let n=self.control.read(&mut b);
  if n==0{self.policy.retire(policy::PROTOCOL);}
  else if n!=libdunit::EAGAIN{if n!=b.len() as isize{self.policy.retire(policy::PROTOCOL);}else{let action=self.policy.control(&b);self.action(action);}}
  if matches!(self.policy.phase,policy::Phase::AwaitGrant|policy::Phase::Running){self.ack();}
 }
}
