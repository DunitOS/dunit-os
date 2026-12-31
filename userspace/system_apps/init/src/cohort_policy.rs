//! Pure, bounded one-shot policy for the opt-in PID1 native Wing cohort.
//! No process or descriptor authority exists in this module. Actual trusted
//! supervisor owns kernel Child objects and local packet descriptors.
extern crate alloc;
use alloc::string::String;

pub const FRAME_LEN: usize = 40;
pub const ACK_LEN: usize = 16;
pub const SELECT: u16 = 1;
pub const STARTED: u16 = 2;
pub const RETIRE: u16 = 3;
pub const RETIRED: u16 = 4;
pub const FAILED: u16 = 5;
pub const PROTOCOL: u32 = 1;
pub const SPAWN: u32 = 2;
pub const GRANT: u32 = 3;
pub const TIMEOUT: u32 = 4;
pub const MEMBER_EXIT: u32 = 5;
pub const SCOPE_TCP_DNS: u32 = 2;

#[derive(Debug,PartialEq,Eq)]
pub struct Catalog { pub ui: String, pub web: String, pub network: String }
fn safe_exec(s: &str) -> bool {
    s.strip_prefix("/system/libexec/").is_some_and(|b| !b.is_empty() && b.len()<=96 && b!="." && b!=".." && b.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c,b'.'|b'-'|b'_')))
}
pub fn parse_catalog(text: &str) -> Option<Catalog> {
    if text.len()>512 { return None; }
    let (mut format,mut ui,mut web,mut network)=(false,None,None,None);
    for raw in text.lines() {
        let line=raw.trim(); if line.is_empty()||line.starts_with('#') { continue; }
        let (key,value)=line.split_once('=')?; let value=value.trim();
        if key.trim()=="format" { if format || value!="1" {return None;} format=true; continue; }
        let value=value.strip_prefix('"')?.strip_suffix('"')?;
        if !safe_exec(value){return None;}
        let dest=match key.trim(){"ui"=>&mut ui,"web"=>&mut web,"network"=>&mut network,_=>return None};
        if dest.replace(value).is_some(){return None;}
    }
    let (u,w,n)=(ui?,web?,network?);
    if !format||u==w||u==n||w==n {return None;}
    Some(Catalog{ui:String::from(u),web:String::from(w),network:String::from(n)})
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Ids { pub web:u64, pub network:u64 }
impl Ids {
    fn valid(self)->bool { self.web>0 && self.network>0 && self.web<u64::MAX-1 && self.network<u64::MAX-1 && self.web!=self.network }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Input { Select(Ids), Retire }
fn u16_at(b:&[u8],i:usize)->u16 {u16::from_le_bytes(b[i..i+2].try_into().unwrap())}
fn u64_at(b:&[u8],i:usize)->u64 {u64::from_le_bytes(b[i..i+8].try_into().unwrap())}
pub fn parse_control(b:&[u8])->Option<Input> {
    if b.len()!=FRAME_LEN || &b[..4]!=b"WNGC" || u16_at(b,4)!=1 || b[24..].iter().any(|&v|v!=0){return None;}
    let ids=Ids{web:u64_at(b,8),network:u64_at(b,16)};
    match u16_at(b,6){SELECT if ids.valid()=>Some(Input::Select(ids)),RETIRE if ids.web==0&&ids.network==0=>Some(Input::Retire),_=>None}
}
pub fn reply(op:u16,ids:Option<Ids>,web_pid:u32,network_pid:u32,status:u32)->[u8;FRAME_LEN]{
    let mut b=[0;FRAME_LEN];b[..4].copy_from_slice(b"WNGC");b[4..6].copy_from_slice(&1u16.to_le_bytes());b[6..8].copy_from_slice(&op.to_le_bytes());
    if let Some(i)=ids {b[8..16].copy_from_slice(&i.web.to_le_bytes());b[16..24].copy_from_slice(&i.network.to_le_bytes());}
    b[24..28].copy_from_slice(&web_pid.to_le_bytes());b[28..32].copy_from_slice(&network_pid.to_le_bytes());b[32..36].copy_from_slice(&status.to_le_bytes());b
}
pub fn network_ack(b:&[u8],network_core:u64)->bool {b.len()==ACK_LEN && &b[..4]==b"WNGN" && u16_at(b,4)==1 && u16_at(b,6)==1 && u64_at(b,8)==network_core}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Phase { Waiting, Starting, AwaitGrant, Running, Retiring, Reaped }
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Action { Launch(Ids), SendStarted([u8;FRAME_LEN]), Ignore, Retire(u32) }
pub struct Policy {pub phase:Phase,pub ids:Option<Ids>,pub web_pid:u32,pub network_pid:u32,pub status:u32}
impl Policy {
    pub const fn new()->Self{Self{phase:Phase::Waiting,ids:None,web_pid:0,network_pid:0,status:0}}
    pub fn retire(&mut self,reason:u32)->Action {
        if matches!(self.phase,Phase::Reaped){return Action::Ignore;}
        if self.status==0 {self.status=reason;}
        self.phase=Phase::Retiring; Action::Retire(self.status)
    }
    pub fn control(&mut self,bytes:&[u8])->Action {
        match (self.phase,parse_control(bytes)){
            (Phase::Waiting,Some(Input::Select(ids)))=>{self.phase=Phase::Starting;self.ids=Some(ids);Action::Launch(ids)},
            (_,Some(Input::Retire))=>self.retire(0),
            _=>self.retire(PROTOCOL),
        }
    }
    /// Call only after both real Child objects exist and grant delivery has
    /// succeeded. A PID here is consistency metadata, not authority itself.
    pub fn children_spawned(&mut self,web:u32,network:u32)->Action {
        if self.phase!=Phase::Starting || web==0 || network==0 || web==network{return self.retire(SPAWN);}
        self.phase=Phase::AwaitGrant;self.web_pid=web;self.network_pid=network;Action::Ignore
    }
    /// The caller obtains sender from actual kernel IPC receipt, not payload.
    /// Ignore unrelated senders; malformed or duplicate ACK of selected child
    /// is fail-closed. No descriptor/handle from this message is accepted.
    pub fn grant_ack(&mut self,sender:u32,attachment:bool,bytes:&[u8])->Action {
        if sender==0||sender!=self.network_pid{return Action::Ignore;}
        let Some(ids)=self.ids else{return self.retire(GRANT);};
        if self.phase!=Phase::AwaitGrant||attachment||!network_ack(bytes,ids.network){return self.retire(GRANT);}
        self.phase=Phase::Running;Action::SendStarted(reply(STARTED,Some(ids),self.web_pid,self.network_pid,0))
    }
    /// Call only after real Child::try_wait/terminate_and_wait on all roles.
    pub fn reaped(&mut self)->Option<[u8;FRAME_LEN]>{if self.phase!=Phase::Retiring{return None;} self.phase=Phase::Reaped;Some(reply(RETIRED,self.ids,0,0,self.status))}
}
#[cfg(test)]
mod tests {
    use super::*;
    const IDS:Ids=Ids{web:22,network:44};
    fn selection()->[u8;FRAME_LEN]{reply(SELECT,Some(IDS),0,0,0)}
    fn ack(id:u64)->[u8;ACK_LEN]{let mut b=[0;ACK_LEN];b[..4].copy_from_slice(b"WNGN");b[4..6].copy_from_slice(&1u16.to_le_bytes());b[6..8].copy_from_slice(&1u16.to_le_bytes());b[8..].copy_from_slice(&id.to_le_bytes());b}
    #[test] fn exact_sealed_catalog(){let base="format=1\nui=\"/system/libexec/wing-ui\"\nweb=\"/system/libexec/wing-web\"\nnetwork=\"/system/libexec/wing-net\"\n";assert!(parse_catalog(base).is_some());for bad in ["\nnet_connect=127\n","\nui=\"/system/libexec/hack\"","\nscope=2","\nformat=1"] {assert!(parse_catalog(&(String::from(base)+bad)).is_none());} assert!(parse_catalog(&base.replace("/system/libexec/wing-net","/app/wing-net")).is_none());assert!(parse_catalog(&base.replace("wing-net","wing-ui")).is_none());}
    #[test] fn invalid_control(){let mut b=selection();b[24]=1;assert!(parse_control(&b).is_none());b=selection();b[36]=1;assert!(parse_control(&b).is_none());assert!(parse_control(&selection()[..39]).is_none());assert!(parse_control(&reply(SELECT,Some(Ids{web:4,network:4}),0,0,0)).is_none());assert!(parse_control(&reply(SELECT,Some(Ids{web:1,network:u64::MAX}),0,0,0)).is_none());assert!(parse_control(&reply(STARTED,Some(IDS),9,10,0)).is_none());}
    #[test] fn genuine_ack_and_retire(){let mut p=Policy::new();assert_eq!(p.control(&selection()),Action::Launch(IDS));assert_eq!(p.children_spawned(7,8),Action::Ignore);assert_eq!(p.grant_ack(7,false,&ack(44)),Action::Ignore);assert_eq!(p.grant_ack(8,false,&ack(44)),Action::SendStarted(reply(STARTED,Some(IDS),7,8,0)));assert_eq!(p.phase,Phase::Running);assert!(p.reaped().is_none());assert_eq!(p.control(&reply(RETIRE,None,0,0,0)),Action::Retire(0));assert_eq!(p.reaped(),Some(reply(RETIRED,Some(IDS),0,0,0)));assert_eq!(p.phase,Phase::Reaped);}
    #[test] fn duplicate_rejected(){let mut p=Policy::new();p.control(&selection());assert_eq!(p.control(&selection()),Action::Retire(PROTOCOL));assert_eq!(p.phase,Phase::Retiring);}
    #[test] fn ack_malformed_or_attachment(){for (attached,bytes) in [(true,ack(44)),(false,ack(22))] {let mut p=Policy::new();p.control(&selection());p.children_spawned(7,8);assert_eq!(p.grant_ack(8,attached,&bytes),Action::Retire(GRANT));assert_eq!(p.phase,Phase::Retiring);}}
    #[test] fn duplicate_ack_retires(){let mut p=Policy::new();p.control(&selection());p.children_spawned(7,8);p.grant_ack(8,false,&ack(44));assert_eq!(p.grant_ack(8,false,&ack(44)),Action::Retire(GRANT));}
    #[test] fn invalid_children(){let mut p=Policy::new();p.control(&selection());assert_eq!(p.children_spawned(8,8),Action::Retire(SPAWN));}
    #[test] fn initial_cancel(){let mut p=Policy::new();assert_eq!(p.control(&reply(RETIRE,None,0,0,0)),Action::Retire(0));assert_eq!(p.reaped(),Some(reply(RETIRED,None,0,0,0)));}
    #[test] fn queued_retire_before_grant_preserves_clean_status(){
        let mut p=Policy::new();assert_eq!(p.control(&selection()),Action::Launch(IDS));assert_eq!(p.phase,Phase::Starting);
        assert_eq!(p.control(&reply(RETIRE,None,0,0,0)),Action::Retire(0));assert_eq!(p.phase,Phase::Retiring);assert_eq!(p.status,0);
        assert_eq!(p.grant_ack(8,false,&ack(44)),Action::Ignore);assert_eq!(p.web_pid,0);assert_eq!(p.network_pid,0);
        assert_eq!(p.reaped(),Some(reply(RETIRED,Some(IDS),0,0,0)));
    }
    #[test] fn queued_nonretire_before_grant_rejected(){
        for packet in [&selection()[..],&selection()[..39],&reply(STARTED,Some(IDS),7,8,0)[..]]{
            let mut p=Policy::new();p.control(&selection());assert_eq!(p.control(packet),Action::Retire(PROTOCOL));assert_eq!(p.phase,Phase::Retiring);
            assert_eq!(p.grant_ack(8,false,&ack(44)),Action::Ignore);assert_eq!(p.web_pid,0);assert_eq!(p.network_pid,0);
        }
    }
}
