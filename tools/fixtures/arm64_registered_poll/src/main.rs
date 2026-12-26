//! Exact existing native Poll wire on actual bounded private ARM owner.
//! The same executable captures ENOSYS on the pre-Poll kernel, and checks
//! real local readiness/timeout/record copies after the service is present.
#![no_std]
#![no_main]
use libdunit::{self as d, wait_set::{self, Interest, Event, ELAPSED}};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { d::exit(201) }
fn check(ok: bool, code: i32) { if !ok { d::exit(code); } }
const READ:u16=1;const WRITE:u16=2;const INVALID:u16=16;const SENTINEL:u16=0xa55a;
#[repr(C)]
#[derive(Clone,Copy,PartialEq,Eq)]
struct Row { fd:i32, requested:u16, returned:u16 }
const _:()=assert!(core::mem::size_of::<Row>()==8);
fn row(fd:i32,requested:u16)->Row {Row{fd,requested,returned:SENTINEL}}
fn raw(ptr:usize,count:usize,deadline:u64)->isize {d::syscall3(d::SYSCALL_POLL,ptr,count,deadline as usize)}
fn poll(rows:&mut [Row],deadline:u64)->isize {raw(rows.as_mut_ptr() as usize,rows.len(),deadline)}
fn now()->u64 {
    let mut stamp=[u64::MAX;2];check(d::syscall2(d::SYSCALL_CLOCK_GET_TIME,1,stamp.as_mut_ptr() as usize)==0,202);
    check(stamp[1]<1_000_000_000,203);stamp[0].checked_mul(1_000_000_000).and_then(|v|v.checked_add(stamp[1])).unwrap_or_else(||d::exit(204))
}
fn cursor(fd:usize)->isize{d::syscall3(d::SYSCALL_SEEK,fd,0,1)}

#[no_mangle]
extern "C" fn _start(argc:usize,argv:usize,_envp:usize)->! {
    check(argc==1&&argv!=0,205);let id=d::get_pid();check(id!=0,206);
    let page=d::vm_map(0,12288,3,34);check(page>0,207);
    let mut input=[0u8;6];check(d::read(0,&mut input)==6&&&input==b"stdin!",208);
    let before=raw(0,0,0);
    if before==d::ENOSYS {
        let mut out=[0u8;22];out[..4].copy_from_slice(b"B4PL");out[4..8].copy_from_slice(&id.to_le_bytes());
        out[8..16].copy_from_slice(&(before as i64).to_le_bytes());out[16..].copy_from_slice(&input);
        check(d::write(1,&out)==22,209);d::exit(0);
    }
    check(before==0,210);check(d::open("data",d::OPEN_READ)==3,211);
    let mut rows=[row(3,READ|WRITE),row(0,READ),row(1,WRITE),row(2,WRITE),row(3,WRITE),row(1,READ),row(i32::MIN,READ|WRITE),row(1024,READ)];
    let original=rows;check(poll(&mut rows,u64::MAX)==5,212);
    for (i,expected) in [READ,READ,WRITE,WRITE,0,0,0,INVALID].into_iter().enumerate(){
        check(rows[i].fd==original[i].fd&&rows[i].requested==original[i].requested&&rows[i].returned==expected,213);
    }
    check(cursor(3)==0,214);let mut data=[0u8;16];check(d::read(3,&mut data)==16&&&data==b"0123456789ABCDEF",215);
    let mut one=[row(3,READ)];check(poll(&mut one,0)==1&&one[0].returned==READ&&cursor(3)==16,216);
    check(d::read(3,&mut [0u8;1])==0&&d::read(0,&mut [0u8;1])==0,217);
    check(d::close(3)==0,218);one=[row(3,READ)];check(poll(&mut one,0)==1&&one[0].returned==INVALID,219);
    check(d::open("data",d::OPEN_READ)==3,220);one=[row(3,READ)];check(poll(&mut one,0)==1&&one[0].returned==READ&&cursor(3)==0,221);
    let mut ignored=[row(-1,READ),row(3,WRITE)];check(poll(&mut ignored,now())==0&&ignored.iter().all(|r|r.returned==0),222);
    // Exact 1024-row maximum, every returned field overwritten. No user
    // stack growth: map real 8KiB+guard test backing and use its first pages.
    let max=unsafe{core::slice::from_raw_parts_mut(page as *mut Row,1024)};
    for r in max.iter_mut(){*r=row(-1,READ);}
    max[2]=row(3,READ);max[1023]=row(777,WRITE);
    check(poll(max,0)==2,223);
    for (i,r) in max.iter().enumerate(){let expected=if i==2{row(3,READ)}else if i==1023{row(777,WRITE)}else{row(-1,READ)};
        let result=if i==2{READ}else if i==1023{INVALID}else{0};check(r.fd==expected.fd&&r.requested==expected.requested&&r.returned==result,224);}
    // Full validation before probing/writing, including ignored rows.
    let mut bad=[row(3,READ),row(-1,4)];let original_bad=bad;
    check(poll(&mut bad,0)==d::EINVAL&&bad==original_bad&&cursor(3)==0,225);
    check(raw(0,1025,0)==d::EINVAL&&raw(0,1,0)==d::EFAULT,226);
    let edge=page as usize+12288-8;unsafe{(edge as *mut Row).write_volatile(row(3,READ));}
    check(raw(edge,2,0)==d::EFAULT&&unsafe{(edge as *const Row).read_volatile()}==row(3,READ),227);
    check(raw(_start as *const () as usize,1,0)==d::EFAULT,228);
    let mut too_far=[row(3,WRITE)];check(poll(&mut too_far,u64::MAX)==d::EOPNOTSUPP&&too_far[0]==row(3,WRITE),229);
    check(poll(&mut too_far,now()+800_000_000)==d::EOPNOTSUPP&&too_far[0]==row(3,WRITE),230);
    let mut measured=[0u64;4];
    let mut sleeping=[row(3,WRITE),row(-1,READ)];let start=now();
    check(poll(&mut sleeping,start+120_000_000)==0&&sleeping.iter().all(|r|r.returned==0),231);
    measured[0]=now()-start;check(measured[0]>=120_000_000,232);
    let mut event=[Event::default()];let start=now();
    check(wait_set::wait(&[Interest::timer(start+100_000_000,44)],&mut event,400_000_000)==Ok(1)
        &&event[0]==Event{token:44,events:ELAPSED,reserved:0,data:0},233);
    measured[1]=now()-start;check(measured[1]>=100_000_000,234);
    let start=now();check(d::syscall1(d::SYSCALL_SLEEP,30)==0,235);measured[2]=now()-start;check(measured[2]>=30_000_000,236);
    let start=now();check(raw(0,0,start+100_000_000)==0,237);measured[3]=now()-start;check(measured[3]>=100_000_000,238);
    check(cursor(3)==0&&d::get_pid()==id,239);
    let mut output=[0u8;62];output[..4].copy_from_slice(b"POLL");output[4..8].copy_from_slice(&id.to_le_bytes());
    for(i,t) in measured.iter().enumerate(){output[8+i*8..16+i*8].copy_from_slice(&t.to_le_bytes());}
    output[40..56].copy_from_slice(&data);output[56..].copy_from_slice(&input);
    check(d::write(1,&output)==62,240);d::exit(0)
}
