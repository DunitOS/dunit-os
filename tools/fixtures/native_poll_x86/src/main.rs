//! Actual x86 native Poll ABI exercise, no POSIX shim or emulated Process.
//! Corresponds to existing native-fd test's poll/pipe, HUP/INVALID,
//! zero-record timeout and producer wake, plus exact raw record bits.
#![no_std]
#![no_main]
use core::sync::atomic::{AtomicU32,Ordering};
use libdunit as d;
const READ:u16=1;const WRITE:u16=2;const HUP:u16=4;const INVALID:u16=16;
#[repr(C)]
#[derive(Clone,Copy,PartialEq,Eq)]
struct Row{fd:i32,requested:u16,returned:u16}
const _:()=assert!(core::mem::size_of::<Row>()==8);
fn row(fd:i32,requested:u16)->Row{Row{fd,requested,returned:0xa55a}}
fn check(ok:bool,reason:&str){if !ok{d::print("[NATIVE-POLL] FAIL ");d::println(reason);d::exit(1)}}
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>)->!{d::println("[NATIVE-POLL] FAIL panic");d::exit(2)}
fn now()->u64{let mut ts=[u64::MAX;2];check(d::syscall2(d::SYSCALL_CLOCK_GET_TIME,1,ts.as_mut_ptr() as usize)==0,"clock");ts[0]*1_000_000_000+ts[1]}
fn raw(ptr:usize,count:usize,deadline:u64)->isize{d::syscall3(d::SYSCALL_POLL,ptr,count,deadline as usize)}
fn poll(r:&mut[Row],deadline:u64)->isize{raw(r.as_mut_ptr() as usize,r.len(),deadline)}
fn pipe()->[u32;2]{let mut fd=[0u32;2];check(d::syscall2(d::SYSCALL_PIPE,fd.as_mut_ptr() as usize,0)==0,"pipe");fd}
#[repr(align(16))]struct Stack([u8;64*1024]);static mut STACK:Stack=Stack([0;64*1024]);static WRITE_FD:AtomicU32=AtomicU32::new(0);
extern "C" fn worker(_:usize)->!{d::sleep_ms(30);check(d::write(WRITE_FD.load(Ordering::SeqCst) as usize,b"p")==1,"producer write");d::thread_exit(0)}
fn join(tid:usize){let mut status=d::WaitStatus::empty();loop{let r=d::thread_join(tid as u32,&mut status);if r==tid as isize{check(status.code==0,"thread exit");return;}check(r==d::EAGAIN,"thread join");d::yield_now();}}
#[no_mangle]
extern "C" fn _start()->!{
    let p=pipe();let mut r=[row(p[0] as i32,READ),row(-1,READ),row(p[1] as i32,WRITE)];
    check(poll(&mut r,0)==1&&r[0].returned==0&&r[1].returned==0&&r[2].returned==WRITE,"empty pipe/ignored fd/writer");
    check(d::write(p[1] as usize,b"a")==1,"write");check(poll(&mut r,0)==2&&r[0].returned==READ,"pipe readable");
    let mut byte=[0u8;1];check(d::read(p[0] as usize,&mut byte)==1&&byte[0]==b'a',"real read");
    check(d::close(p[1] as usize)==0,"writer close");let mut one=[row(p[0] as i32,READ)];check(poll(&mut one,0)==1&&one[0].returned&HUP!=0,"actual pipe HUP");
    check(d::close(p[0] as usize)==0,"reader close");one=[row(p[0] as i32,READ)];check(poll(&mut one,0)==1&&one[0].returned==INVALID,"actual closed fd INVALID");
    let start=now();check(raw(0,0,start+40_000_000)==0&&now()-start>=40_000_000,"absolute zero-record timeout");
    let p=pipe();WRITE_FD.store(p[1],Ordering::SeqCst);let top=unsafe{(core::ptr::addr_of_mut!(STACK.0)as*mut u8).add(64*1024)};
    let tid=d::thread_create(worker,top,0);check(tid>0,"create producer");let mut one=[row(p[0] as i32,READ)];
    check(poll(&mut one,now()+1_000_000_000)==1&&one[0].returned==READ,"actual producer wake");check(d::read(p[0] as usize,&mut byte)==1&&byte[0]==b'p',"wake data");join(tid as usize);
    let mut bad=[row(p[0] as i32,READ),row(-1,4)];let before=bad;check(poll(&mut bad,0)==d::EINVAL&&bad==before,"full array validation");
    check(raw(0,1025,0)==d::EINVAL&&raw(0,1,0)==d::EFAULT,"copy/count validation");
    check(d::close(p[0] as usize)==0&&d::close(p[1] as usize)==0,"cleanup");d::println("[NATIVE-POLL] real pipe/read/write/HUP/INVALID, timeout, producer wake, validation PASS");d::exit(0)
}
