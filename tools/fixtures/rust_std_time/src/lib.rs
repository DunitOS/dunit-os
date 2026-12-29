#![no_std]
#![allow(unexpected_cfgs, dead_code)]
#[cfg(not(all(target_arch = "x86_64", target_os = "dunit", target_env = "musl")))]
compile_error!("Requires the explicit native Dunit Rust target");
use core::time::Duration;
#[path = "../../rust_std_pal/upstream/library/std/src/sys/pal/dunit_abi.rs"]
mod dunit_abi;
#[path = "../upstream/library/std/src/sys/pal/dunit_time.rs"]
mod dunit_time;
use dunit_time::{Stamp, CLOCK_MONOTONIC, CLOCK_REALTIME, EINVAL};
unsafe extern "C" { fn _exit(status: i32) -> !; }
#[panic_handler] fn panic(_: &core::panic::PanicInfo<'_>) -> ! { unsafe { _exit(101) } }
// C compares independent native samples bracketing the Rust clock read.
#[repr(C)]
pub struct ClockPair { pub sec: i64, pub nsec: u32, pub pad: u32 }
#[no_mangle]
pub extern "C" fn rust_time_sample(id: i32, result: &mut ClockPair) -> i32 {
    match dunit_time::try_clock(id) {
        Ok(stamp) => { *result = ClockPair { sec: stamp.seconds(), nsec: stamp.nanos(), pad: 0 }; 0 }
        Err(e) => e,
    }
}
#[no_mangle]
pub extern "C" fn rust_time_arithmetic() -> i32 {
    let d = Duration::new(0,200);
    let before = Stamp::new(-1, 999_999_900).unwrap();
    let after = Stamp::new(0,100).unwrap();
    if before.checked_add(d)!=Some(after) || after.checked_sub(d)!=Some(before) { return 11; }
    if after.duration_since(before)!=Ok(d) || before.duration_since(after)!=Err(d) { return 12; }
    if Stamp::new(5,-1).is_some() || Stamp::new(5,1_000_000_000).is_some() { return 13; }
    if Stamp::MAX.checked_add(Duration::from_nanos(1)).is_some() || Stamp::MIN.checked_sub(Duration::from_nanos(1)).is_some() { return 14; }
    if Stamp::MAX.duration_since(Stamp::MIN)!=Ok(Duration::MAX) || Stamp::MIN.duration_since(Stamp::MAX)!=Err(Duration::MAX) { return 15; }
    if Stamp::MIN.checked_add(Duration::MAX)!=Some(Stamp::MAX) || Stamp::MAX.checked_sub(Duration::MAX)!=Some(Stamp::MIN) { return 16; }
    if dunit_time::try_clock(1234)!=Err(EINVAL) || dunit_abi::errno()!=EINVAL { return 17; }
    let begin=match dunit_time::try_clock(CLOCK_MONOTONIC) { Ok(x)=>x,Err(_)=>return 18 };
    if dunit_time::sleep_for(Duration::ZERO).is_err() || dunit_time::sleep_for(Duration::from_millis(25)).is_err() { return 19; }
    let end=match dunit_time::try_clock(CLOCK_MONOTONIC) { Ok(x)=>x,Err(_)=>return 20 };
    let Ok(elapsed)=end.duration_since(begin) else{return 21};
    if elapsed < Duration::from_millis(25) || elapsed > Duration::from_secs(10) { return 22; }
    if dunit_time::try_clock(CLOCK_REALTIME).is_err() { return 23; }
    0
}
