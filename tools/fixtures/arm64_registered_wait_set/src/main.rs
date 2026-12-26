//! Real native WaitSet calls on explicitly owned local regular file and
//! redirected stream bindings, actual timers, shared Sleep generation.
#![no_std]
#![no_main]
use libdunit::{self as d, wait_set::{self, Interest, Event, READ, WRITE, ELAPSED, INFINITE}};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { d::exit(201) }
fn check(ok: bool, code: i32) { if !ok { d::exit(code); } }
fn now() -> u64 {
    let mut stamp=[u64::MAX;2];
    check(d::syscall2(d::SYSCALL_CLOCK_GET_TIME,1,stamp.as_mut_ptr() as usize)==0,202);
    check(stamp[1]<1_000_000_000,203);
    stamp[0].checked_mul(1_000_000_000).and_then(|v|v.checked_add(stamp[1])).unwrap_or_else(||d::exit(204))
}
const SENTINEL: Event=Event{token:u64::MAX,events:u32::MAX,reserved:u32::MAX,data:u64::MAX};
fn event(token:u64, events:u32)->Event {Event{token,events,reserved:0,data:0}}
fn raw(input:usize,count:usize,output:usize,capacity:usize,timeout:u64,flags:usize)->isize {
    d::syscall6(d::SYSCALL_WAIT_SET_WAIT,input,count,output,capacity,timeout as usize,flags)
}
fn cursor(fd:usize)->isize {d::syscall3(d::SYSCALL_SEEK,fd,0,1)}

#[no_mangle]
extern "C" fn _start(argc:usize,argv:usize,_envp:usize)->! {
    check(argc==1&&argv!=0,205);
    let id=d::get_pid();check(id!=0,206);
    let page=d::vm_map(0,4096,3,34);check(page>0,207);
    check(d::open("data",d::OPEN_READ)==3,208);
    let mut events=[SENTINEL;6];
    let interests=[Interest::descriptor(3,READ|WRITE,10),Interest::timer(now(),11),
        Interest::descriptor(0,READ,12),Interest::descriptor(1,WRITE,13),
        Interest::descriptor(3,WRITE,14),Interest::descriptor(1,READ,15)];
    check(wait_set::wait(&interests,&mut events,INFINITE)==Ok(4),209);
    check(events==[event(10,READ),event(11,ELAPSED),event(12,READ),event(13,WRITE),SENTINEL,SENTINEL]&&cursor(3)==0,210);
    let mut data=[0u8;16];check(d::read(3,&mut data)==16&&&data==b"0123456789ABCDEF",211);
    let mut input=[0u8;6];check(d::read(0,&mut input)==6&&&input==b"stdin!",212);
    let mut one=[SENTINEL];
    // EOF is readable without consuming anything; actual data and cursor
    // remain exactly unchanged by the non-consuming level snapshot.
    check(wait_set::wait(&[Interest::descriptor(3,READ,16)],&mut one,0)==Ok(1)&&one[0]==event(16,READ)&&cursor(3)==16,213);
    check(d::read(3,&mut [0u8;1])==0&&d::read(0,&mut [0u8;1])==0,214);
    one=[SENTINEL];check(wait_set::wait(&[Interest::descriptor(3,WRITE,17)],&mut one,0)==Ok(0)&&one[0]==SENTINEL,215);
    check(d::close(3)==0&&wait_set::wait(&[Interest::descriptor(3,READ,18)],&mut one,0)==Err(d::EBADF)&&one[0]==SENTINEL,216);
    check(d::open("data",d::OPEN_READ)==3&&cursor(3)==0,217);
    check(wait_set::wait(&[Interest::descriptor(3,READ,19)],&mut one,INFINITE)==Ok(1)&&one[0]==event(19,READ)&&cursor(3)==0,218);
    one=[SENTINEL];
    let valid=Interest::descriptor(3,READ,20);
    let invalid=Interest{interest:0x80000000,..valid};
    let out=one.as_mut_ptr() as usize;
    check(raw(0,0,0,0,0,1)==d::EINVAL&&raw(0,65,0,65,0,0)==d::EINVAL&&raw(0,1,0,0,0,0)==d::EINVAL,219);
    check(wait_set::wait(&[invalid],&mut one,0)==Err(d::EINVAL)&&one[0]==SENTINEL,220);
    check(wait_set::wait(&[Interest::ipc(21)],&mut one,0)==Err(d::EOPNOTSUPP)&&one[0]==SENTINEL,221);
    check(wait_set::wait(&[Interest::process(id,22)],&mut one,0)==Err(d::EOPNOTSUPP)&&one[0]==SENTINEL,222);
    check(wait_set::wait(&[Interest::descriptor(1024,READ,23)],&mut one,0)==Err(d::EBADF)&&one[0]==SENTINEL,223);
    let edge=page as usize+4088;
    unsafe{(edge as *mut u64).write_volatile(0xaabb_ccdd_eeff_1122);}
    check(raw(&valid as *const Interest as usize,1,edge,1,0,0)==d::EFAULT&&unsafe{(edge as *const u64).read_volatile()}==0xaabb_ccdd_eeff_1122,224);
    check(raw(edge,1,out,1,0,0)==d::EFAULT&&one[0]==SENTINEL,225);
    check(raw(0,0,0,0,0,0)==0,226);
    check(wait_set::wait(&[Interest::timer(now()+800_000_000,24)],&mut one,INFINITE)==Err(d::EOPNOTSUPP)&&one[0]==SENTINEL,227);
    check(wait_set::wait(&[Interest::descriptor(3,WRITE,25)],&mut one,INFINITE)==Err(d::EOPNOTSUPP)&&one[0]==SENTINEL,228);
    // Actual IRQ TIMER event, then ordinary Sleep, then shorter timeout
    // wins over the immutable later timer, then no-interest timeout.
    let mut measured=[0u64;4];
    let start=now();
    check(wait_set::wait(&[Interest::timer(start+120_000_000,26)],&mut one,450_000_000)==Ok(1)&&one[0]==event(26,ELAPSED),229);
    measured[0]=now()-start;check(measured[0]>=120_000_000,230);
    check(d::syscall1(d::SYSCALL_SLEEP,0)==0,231);
    let start=now();check(d::syscall1(d::SYSCALL_SLEEP,30)==0,232);measured[1]=now()-start;check(measured[1]>=30_000_000,233);
    one=[SENTINEL];let start=now();
    check(wait_set::wait(&[Interest::timer(start+400_000_000,27)],&mut one,160_000_000)==Ok(0)&&one[0]==SENTINEL,234);
    measured[2]=now()-start;check(measured[2]>=160_000_000,235);
    let start=now();check(wait_set::wait(&[],&mut [],100_000_000)==Ok(0),236);measured[3]=now()-start;check(measured[3]>=100_000_000,237);
    check(cursor(3)==0&&d::get_pid()==id,238);
    let mut output=[0u8;62];output[..4].copy_from_slice(b"WAIT");output[4..8].copy_from_slice(&id.to_le_bytes());
    for (i,t) in measured.iter().enumerate(){output[8+i*8..16+i*8].copy_from_slice(&t.to_le_bytes());}
    output[40..56].copy_from_slice(&data);output[56..].copy_from_slice(&input);
    check(d::write(1,&output)==62,239);d::exit(0)
}
