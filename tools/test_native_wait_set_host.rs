//! Shared native request/owned snapshot and level-ready event planner.
extern crate alloc;
extern crate dunit_wait_abi;
mod native_call { pub mod numbers { include!("../kernel/src/native_syscall_numbers.rs"); } }
#[path = "../kernel/src/native_wait_set.rs"] mod native_wait_set;
use dunit_wait_abi::*;
use native_call::numbers::{EINVAL, EBADF};
use native_wait_set::{Request, Evaluation, deadline};
fn bytes(interests:&[Interest])->Vec<u8>{
    let mut b=Vec::new();for i in interests {
        b.extend_from_slice(&i.kind.to_le_bytes());b.extend_from_slice(&i.interest.to_le_bytes());
        b.extend_from_slice(&i.object.to_le_bytes());b.extend_from_slice(&i.token.to_le_bytes());b.extend_from_slice(&i.deadline_ns.to_le_bytes());
    } b
}
#[test]
fn bounds_and_opaque_authority(){
    assert!(matches!(Request::validate(65,65,0),Err(EINVAL)));
    assert!(matches!(Request::validate(1,0,0),Err(EINVAL)));
    assert!(matches!(Request::validate(0,0,1),Err(EINVAL)));
    let req=Request::validate(2,2,0).unwrap();assert_eq!((req.input_len(),req.output_len()),(64,48));
    let records=bytes(&[Interest::descriptor(3,READ,1),Interest::descriptor(4,WRITE,2)]);
    let mut visited=Vec::new();assert!(matches!(req.snapshot(&records,|i|{visited.push(i.object);if i.object==4{Err(EBADF)}else{Ok(17)}}),Err(EBADF)));assert_eq!(visited,[3,4]);
    let malformed=Interest{interest:0x100,..Interest::descriptor(3,READ,1)};
    assert!(matches!(Request::validate(1,1,0).unwrap().snapshot(&bytes(&[malformed]),|_|panic!("malformed authority callback")),Err(EINVAL)));
    assert!(matches!(Request::validate(1,1,0).unwrap().snapshot(&[],|_|Ok(0)),Err(EINVAL)));
}
#[test]
fn actual_opaque_probe_fifo_and_wire(){
    let i=[Interest::descriptor(7,READ,5),Interest::timer(10,9),Interest::ipc(13),Interest::process(4,17)];
    let owned=Request::validate(4,4,0).unwrap().snapshot(&bytes(&i),|entry|Ok(entry.object+100)).unwrap();
    let mut visit=Vec::new();let ready=owned.evaluate(10,100,|entry,binding|{visit.push((entry.kind,binding));match entry.kind{DESCRIPTOR=>(READ,0),IPC=>(0,0),PROCESS=>(EXITED,u64::MAX),_=>panic!("timer probe")}}).unwrap();
    let Evaluation::Ready(data)=ready else{panic!()};let expected=[Event{token:5,events:READ,reserved:0,data:0},Event{token:9,events:ELAPSED,reserved:0,data:0},Event{token:17,events:EXITED,reserved:0,data:u64::MAX}];assert_eq!(data,expected.into_iter().flat_map(Event::encode).collect::<Vec<_>>());assert_eq!(visit,[(DESCRIPTOR,107),(IPC,100),(PROCESS,104)]);
}
#[test]
fn exact_timeout_and_no_early_timer(){
    assert_eq!(deadline(20,0),20);assert_eq!(deadline(20,INFINITE),INFINITE);assert_eq!(deadline(u64::MAX-2,20),u64::MAX-1);
    let owned=Request::validate(1,1,0).unwrap().snapshot(&bytes(&[Interest::timer(100,77)]),|_|Ok(0)).unwrap();
    assert!(matches!(owned.evaluate(60,200,|_,_|panic!()).unwrap(),Evaluation::Wait(100)));
    assert!(matches!(owned.evaluate(60,90,|_,_|panic!()).unwrap(),Evaluation::Wait(90)));
    assert!(matches!(owned.evaluate(90,90,|_,_|panic!()).unwrap(),Evaluation::Ready(bytes) if bytes.is_empty()));
    assert!(matches!(owned.evaluate(100,200,|_,_|panic!()).unwrap(),Evaluation::Ready(bytes) if bytes==Event{token:77,events:ELAPSED,reserved:0,data:0}.encode()));
    let empty=Request::validate(0,0,0).unwrap().snapshot(&[],|_|panic!()).unwrap();assert!(matches!(empty.evaluate(1,10,|_,_|panic!()).unwrap(),Evaluation::Wait(10)));assert!(matches!(empty.evaluate(10,10,|_,_|panic!()).unwrap(),Evaluation::Ready(bytes) if bytes.is_empty()));
}
