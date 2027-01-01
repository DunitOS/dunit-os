#![no_std]
//! Bounded, typed messages for the private Live installer endpoint. This is
//! not a public shell interface and carries no arbitrary command strings.
extern crate alloc;
use alloc::{format,string::String};
pub const MAX_PACKET:usize=4096;
pub const MAX_BODY:usize=3800;
pub const APP:&str="/system/libexec/gui_welcome";
pub const POLICY:&str="/system/boot-services/live-welcome.policy";
pub const POLICY_BYTES:&[u8]=b"name = \"live-welcome\"\nexec = \"/system/libexec/gui_welcome\"\n";
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Request<'a>{List,Whole(&'a str),Free(&'a str,u64),Partition(&'a str,u32),Apply(u32),Cancel}
fn digits(s:&str)->bool{!s.is_empty()&&s.bytes().all(|b|b.is_ascii_digit())}
pub fn device_name(s:&str)->bool{
 if s.len()>24{return false;}
 if let Some(t)=s.strip_prefix("nvme"){
  return t.split_once('n').is_some_and(|(a,b)|digits(a)&&digits(b));
 }
 if let Some(t)=s.strip_prefix("sd"){return !t.is_empty()&&t.bytes().all(|c|c.is_ascii_lowercase());}
 if let Some(t)=s.strip_prefix("vd"){return digits(t);}
 false
}
pub fn parse(input:&[u8])->Option<Request<'_>>{
 if input.is_empty()||input.len()>128||input.iter().any(|b|!b.is_ascii()||b.is_ascii_control()){return None;}
 let s=core::str::from_utf8(input).ok()?;
 let mut words=s.split(' ');
 if words.next()!=Some("DUNIT-INSTALL-1"){return None;}
 let op=words.next()?;
 let req=match op{
  "LIST"=>Request::List,
  "CANCEL"=>Request::Cancel,
  "WHOLE"=>Request::Whole(words.next().filter(|v|device_name(v))?),
  "FREE"=>{let d=words.next().filter(|v|device_name(v))?;let v=words.next().filter(|v|digits(v))?.parse::<u64>().ok()?;if v==0||v>1_048_576{return None;}Request::Free(d,v)},
  "PARTITION"=>{let d=words.next().filter(|v|device_name(v))?;let n=words.next().filter(|v|digits(v))?.parse::<u32>().ok()?;if !(1..=128).contains(&n){return None;}Request::Partition(d,n)},
  "APPLY"=>{let t=words.next().filter(|v|digits(v))?.parse::<u32>().ok()?;if t==0{return None;}Request::Apply(t)},
  _=>return None,
 };
 (words.next().is_none()).then_some(req)
}
pub fn encode(r:Request<'_>)->String{
 match r{
  Request::List=>String::from("DUNIT-INSTALL-1 LIST"),
  Request::Cancel=>String::from("DUNIT-INSTALL-1 CANCEL"),
  Request::Whole(d)=>format!("DUNIT-INSTALL-1 WHOLE {d}"),
  Request::Free(d,n)=>format!("DUNIT-INSTALL-1 FREE {d} {n}"),
  Request::Partition(d,n)=>format!("DUNIT-INSTALL-1 PARTITION {d} {n}"),
  Request::Apply(t)=>format!("DUNIT-INSTALL-1 APPLY {t}"),
 }
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Kind{List,Plan,Success,Error,Cancelled,Unknown}
fn label(kind:Kind)->&'static str{match kind{Kind::List=>"LIST",Kind::Plan=>"PLAN",Kind::Success=>"SUCCESS",Kind::Error=>"ERROR",Kind::Cancelled=>"CANCELLED",Kind::Unknown=>"UNKNOWN"}}
pub fn reply(kind:Kind,token:u32,body:&str)->Option<String>{
 if body.len()>MAX_BODY{return None;}
 let message=format!("DUNIT-INSTALL-1 {} {}\n{}",label(kind),token,body);
 (message.len()<=MAX_PACKET).then_some(message)
}
pub fn parse_reply(bytes:&[u8])->Option<(Kind,u32,&str)>{
 if bytes.is_empty()||bytes.len()>MAX_PACKET{return None;}
 let s=core::str::from_utf8(bytes).ok()?;
 let(head,body)=s.split_once('\n')?;
 if body.len()>MAX_BODY{return None;}
 let mut w=head.split(' ');if w.next()!=Some("DUNIT-INSTALL-1"){return None;}
 let k=match w.next()?{"LIST"=>Kind::List,"PLAN"=>Kind::Plan,"SUCCESS"=>Kind::Success,"ERROR"=>Kind::Error,"CANCELLED"=>Kind::Cancelled,"UNKNOWN"=>Kind::Unknown,_=>return None};
 let t=w.next().filter(|v|digits(v))?.parse::<u32>().ok()?;
 if w.next().is_some()||(k==Kind::Plan&&t==0){return None;}
 Some((k,t,body))
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn legitimate_requests_roundtrip(){
  for r in [Request::List,Request::Cancel,Request::Whole("nvme0n1"),Request::Free("sda",10240),Request::Partition("vd0",7),Request::Apply(9)]{
   assert_eq!(parse(encode(r).as_bytes()),Some(r));
  }
 }
 #[test]fn refuses_injection_and_unbounded_values(){
  for s in ["DUNIT-INSTALL-1 FREE nvme0n1 0","DUNIT-INSTALL-1 FREE nvme0n1 99999999999999999","DUNIT-INSTALL-1 PARTITION sda 0","DUNIT-INSTALL-1 PARTITION sda 129","DUNIT-INSTALL-1 APPLY 0","DUNIT-INSTALL-1 WHOLE ramblk0","DUNIT-INSTALL-1 WHOLE sda --yes","DUNIT-INSTALL-1 FREE nvme0n1 10\nblkwrite","DUNIT-INSTALL-1 SHELL lsblk","DUNIT-INSTALL-1 WHOLE nvme0n1/p1"]{assert_eq!(parse(s.as_bytes()),None);}
 }
 #[test]fn result_framing_distinguishes_plan_and_uncertain(){
  for k in [Kind::Plan,Kind::Unknown,Kind::Success,Kind::Error]{let m=reply(k,2,"line one\nline two").unwrap();assert_eq!(parse_reply(m.as_bytes()),Some((k,2,"line one\nline two")));}
  assert!(reply(Kind::List,0,&"x".repeat(MAX_BODY+1)).is_none());
  assert!(parse_reply(b"DUNIT-INSTALL-1 PLAN 0\nwrong").is_none());
 }
}
