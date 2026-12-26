//! An ordinary SDK entry point in the actual registered task runtime.
//! Both high-level time API and exact low-level owner-checked wire transfer.
#![no_std]
#![no_main]

use dunit::time::Instant;
use libdunit::{self as d, EFAULT, EINVAL, EOPNOTSUPP, SYSCALL_CLOCK_GET_TIME, SYSCALL_GET_PID};

fn check(ok: bool, code: i32) { if !ok { d::exit(code); } }
fn clock(id: usize, out: usize) -> isize { d::syscall2(SYSCALL_CLOCK_GET_TIME,id,out) }
fn ns(sec: u64, nanos: u64) -> Option<u64> {
    (nanos<1_000_000_000).then_some(())?;
    sec.checked_mul(1_000_000_000)?.checked_add(nanos)
}

fn raw_now(code: i32) -> u64 {
    let mut time=[u64::MAX; 2];
    check(clock(1,time.as_mut_ptr() as usize)==0,code);
    ns(time[0],time[1]).unwrap_or_else(||d::exit(code))
}

#[dunit::main]
fn main() -> dunit::Result<()> {
    // Genuine selected owner identity, not a fixture-side PID constant.
    let identity=dunit::process::id();
    check(identity!=0 && d::syscall0(SYSCALL_GET_PID)==identity as isize,201);
    let begun=Instant::now()?;
    let first=raw_now(202);
    check(first>0,203);

    // Wire permits unaligned output; surrounding bytes must stay untouched.
    let mut bytes=[0xa5;18];
    check(clock(1,bytes.as_mut_ptr() as usize+1)==0,204);
    let sec=u64::from_le_bytes(bytes[1..9].try_into().unwrap());
    let nanos=u64::from_le_bytes(bytes[9..17].try_into().unwrap());
    check(ns(sec,nanos).is_some_and(|t|t>first) && bytes[0]==0xa5 && bytes[17]==0xa5,205);

    // UTC has no qualified source on this ARM boot path. Do not return
    // monotonic time as wall clock, nor mutate a rejected output buffer.
    check(dunit::time::realtime_secs()==Err(dunit::Error(EOPNOTSUPP)),206);
    let mut sentinel=[0x1234_5678_9abc_def0u64,0xaabb_ccdd_eeff_1122];
    let saved=sentinel;
    check(clock(0,sentinel.as_mut_ptr() as usize)==EOPNOTSUPP && sentinel==saved,207);
    check(clock(2,sentinel.as_mut_ptr() as usize)==EINVAL && sentinel==saved,208);
    check(clock(2,0)==EINVAL && clock(1,0)==EFAULT,209);
    check(clock(1,usize::MAX-7)==EFAULT && clock(1,main as *const () as usize)==EFAULT,210);

    // Actual scoped heap mapping; deliberately map just one page at the
    // arena frontier. A 16-byte output crossing its final 8 bytes faults
    // without committing even a prefix in the current task's page.
    let page=d::vm_map(0,4096,3,34);
    check(page>0,211);
    let edge=page as usize+4088;
    unsafe { (edge as *mut u64).write_volatile(saved[0]); }
    check(clock(1,edge)==EFAULT && unsafe{(edge as *const u64).read_volatile()}==saved[0],212);

    let mut input=[0u8;6];
    check(d::read(0,&mut input)==6 && &input==b"actual" && d::read(0,&mut[0u8;1])==0,213);
    let mut cwd=[0xa5;8];
    check(d::getcwd(&mut cwd)==1 && &cwd[..2]==b"/\0" && cwd[2]==0xa5,214);
    check(dunit::process::id()==identity,215);
    check(Instant::now()?>begun && begun.elapsed()?.as_nanos()>0,216);
    let last=raw_now(217);
    check(last>first,218);

    // Host evidence correlates the *actual* guest identity and clock words
    // with both retired task records; no hardcoded expected PID or timestamp.
    let mut out=[0u8;30];
    out[..4].copy_from_slice(b"CLK1");
    out[4..8].copy_from_slice(&identity.to_le_bytes());
    out[8..16].copy_from_slice(&first.to_le_bytes());
    out[16..24].copy_from_slice(&last.to_le_bytes());
    out[24..].copy_from_slice(&input);
    check(d::write(1,&out)==out.len() as isize && dunit::process::id()==identity,219);
    Ok(())
}
