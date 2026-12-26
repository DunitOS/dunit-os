//! Actual native SDK app, unchanged registry user context on real Sleep.
#![no_std]
#![no_main]
use core::ptr;
use libdunit::{syscall1, syscall2, SYSCALL_CLOCK_GET_TIME, SYSCALL_SLEEP};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    libdunit::exit(201)
}
fn check(ok: bool, code: i32) {
    if !ok { libdunit::exit(code); }
}
fn now() -> u64 {
    let mut stamp = [u64::MAX; 2];
    check(syscall2(SYSCALL_CLOCK_GET_TIME, 1, stamp.as_mut_ptr() as usize) == 0,202);
    check(stamp[1] < 1_000_000_000,203);
    stamp[0].checked_mul(1_000_000_000).and_then(|v| v.checked_add(stamp[1]))
        .unwrap_or_else(|| libdunit::exit(204))
}
#[no_mangle]
extern "C" fn _start(argc: usize, argv: usize, _envp: usize) -> ! {
    check(argc == 1 && argv != 0,205);
    let id = libdunit::get_pid();
    check(id != 0,206);
    let mut input=[0u8;6];
    check(libdunit::read(0,&mut input)==6 && &input==b"sleep!",207);
    let page=libdunit::vm_map(0,4096,3,34);
    check(page>0,208);
    let marker=u64::from(id)^0x1234_5678_89ab_cdef;
    unsafe{ptr::write_volatile(page as *mut u64,marker);}
    check(syscall1(SYSCALL_SLEEP,0)==0,209);
    check(syscall1(SYSCALL_SLEEP,501)==-22,210);
    check(syscall1(SYSCALL_SLEEP,usize::MAX)==-22,211);
    let mut elapsed=[0u64;3];
    for (i,duration) in [75u64,120,500].into_iter().enumerate(){
        let before=now();
        // Exercise actual SDK wrapper as well as native checked return.
        if i==1 {libdunit::sleep_ms(duration);} else {
            check(syscall1(SYSCALL_SLEEP,duration as usize)==0,212);
        }
        elapsed[i]=now().checked_sub(before).unwrap_or_else(||libdunit::exit(213));
        check(elapsed[i]>=duration*1_000_000,214);
        check(unsafe{ptr::read_volatile(page as *const u64)}==marker && libdunit::get_pid()==id,215);
    }
    let mut output=[0u8;38];
    output[..4].copy_from_slice(b"SLEP");
    output[4..8].copy_from_slice(&id.to_le_bytes());
    for (i,t) in elapsed.iter().enumerate(){output[8+i*8..16+i*8].copy_from_slice(&t.to_le_bytes());}
    output[32..].copy_from_slice(&input);
    check(libdunit::write(1,&output)==38,216);
    libdunit::exit(0)
}
