//! Explicitly exercise real remaining-job admission bound: repeatedly
//! block on the existing Sleep service, then request a full interval that
//! cannot fit the remaining absolute job deadline. EAGAIN is not success.
#![no_std]
#![no_main]
use libdunit::{syscall1, syscall2, SYSCALL_CLOCK_GET_TIME, SYSCALL_SLEEP};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { libdunit::exit(201) }
fn check(ok: bool, code: i32) { if !ok { libdunit::exit(code); } }
fn now() -> u64 {
    let mut stamp=[u64::MAX;2];
    check(syscall2(SYSCALL_CLOCK_GET_TIME,1,stamp.as_mut_ptr() as usize)==0,202);
    check(stamp[1]<1_000_000_000,203);
    stamp[0].checked_mul(1_000_000_000).and_then(|v|v.checked_add(stamp[1]))
        .unwrap_or_else(||libdunit::exit(204))
}
#[no_mangle]
extern "C" fn _start() -> ! {
    let id=libdunit::get_pid();check(id!=0,205);
    let mut input=[0u8;6];check(libdunit::read(0,&mut input)==6&&&input==b"sleep!",206);
    check(libdunit::vm_map(0,4096,3,34)>0,207);
    let origin=now();let mut elapsed=0u64;let mut completed=0u32;
    while elapsed<7_575_000_000 {
        let remaining=7_575_000_000-elapsed;
        let ms=((remaining+999_999)/1_000_000).min(500);
        check(syscall1(SYSCALL_SLEEP,ms as usize)==0,208);
        completed+=1;
        elapsed=now().checked_sub(origin).unwrap_or_else(||libdunit::exit(209));
    }
    let before=now();
    check(syscall1(SYSCALL_SLEEP,500)==-11,210);
    let after=now();
    let rejected_elapsed=after.checked_sub(before).unwrap_or_else(||libdunit::exit(211));
    check(rejected_elapsed<500_000_000,212);
    check(libdunit::get_pid()==id,213);
    let mut output=[0u8;34];output[..4].copy_from_slice(b"BND!");output[4..8].copy_from_slice(&id.to_le_bytes());output[8..12].copy_from_slice(&completed.to_le_bytes());output[12..20].copy_from_slice(&elapsed.to_le_bytes());output[20..28].copy_from_slice(&rejected_elapsed.to_le_bytes());output[28..].copy_from_slice(&input);
    check(libdunit::write(1,&output)==34,214);libdunit::exit(0)
}
