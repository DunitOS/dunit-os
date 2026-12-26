//! Existing native Poll wire validation and owned array evaluator.
extern crate alloc;
mod native_call { pub mod numbers { include!("../kernel/src/native_syscall_numbers.rs"); } }
#[path="../kernel/src/native_poll.rs"] mod native_poll;
use native_poll::{Request,Rows,complete,POLL_READ,POLL_WRITE,POLL_HUP,POLL_INVALID};
use native_call::numbers::EINVAL;
fn bytes(records:&[(i32,u16,u16)])->Vec<u8>{let mut b=Vec::new();for(fd,events,returned)in records{b.extend(fd.to_le_bytes());b.extend(events.to_le_bytes());b.extend(returned.to_le_bytes());}b}
#[test]
fn exact_bounds_and_full_validation(){
    assert!(matches!(Request::validate(1025),Err(EINVAL)));assert_eq!(Request::validate(1024).unwrap().length(),8192);
    assert!(matches!(Rows::validate(Request::validate(1).unwrap(),vec![0;7]),Err(EINVAL)));
    assert!(matches!(Rows::validate(Request::validate(2).unwrap(),bytes(&[(3,1,0xffff),(-9,4,0xffff)])),Err(EINVAL)));
}
#[test]
fn ready_row_count_and_ignored_negative_exact_wire(){
    let mut rows=Rows::validate(Request::validate(4).unwrap(),bytes(&[(-1,3,99),(3,3,99),(3,1,99),(77,0,99)])).unwrap();
    assert_eq!(rows.descriptors().collect::<Vec<_>>(),[-1,3,3,77]);let mut probed=Vec::new();
    assert_eq!(rows.evaluate(|i,fd,e|{probed.push((i,fd,e));match i{1=>POLL_READ|POLL_WRITE,2=>POLL_HUP,3=>POLL_INVALID,_=>panic!()}}),3);
    assert_eq!(probed,[(1,3,3),(2,3,1),(3,77,0)]);
    assert_eq!(rows.bytes(),bytes(&[(-1,3,0),(3,3,3),(3,1,4),(77,0,16)]));
    assert_eq!(rows.evaluate(|_,_,_|0),0);assert_eq!(rows.bytes(),bytes(&[(-1,3,0),(3,3,0),(3,1,0),(77,0,0)]));
}
#[test]
fn snapshot_absolute_no_early_timeout(){
    assert!(complete(1,u64::MAX,||panic!("ready shortcut")));assert!(complete(0,0,||panic!("snapshot shortcut")));
    assert!(!complete(0,100,||99));assert!(complete(0,100,||100));assert!(!complete(0,u64::MAX,||100));
    let mut empty=Rows::validate(Request::validate(0).unwrap(),Vec::new()).unwrap();assert_eq!(empty.len(),0);assert_eq!(empty.evaluate(|_,_,_|panic!()),0);
}
