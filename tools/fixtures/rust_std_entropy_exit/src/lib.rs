#![no_std]
#![allow(unexpected_cfgs, dead_code)]
#[cfg(not(all(target_arch="x86_64",target_os="dunit",target_env="musl")))]
compile_error!("Requires the explicit native Dunit Rust target");
#[path="../../rust_std_pal/upstream/library/std/src/sys/pal/dunit_abi.rs"]
pub(crate) mod dunit_abi;
#[path="../upstream/library/std/src/sys/random/dunit.rs"] mod dunit_random;
#[path="../upstream/library/std/src/sys/pal/dunit_exit.rs"] mod dunit_exit;
mod sys {pub(crate) mod pal {pub(crate) use crate::dunit_abi;}}
unsafe extern "C" {fn _exit(status:i32)->!;}
#[panic_handler]fn panic(_: &core::panic::PanicInfo<'_>)->! {unsafe{_exit(101)}}
const EAGAIN:i32=11;const N:usize=9000;const GUARD:usize=16;const SENTINEL:u8=0xa5;
#[unsafe(no_mangle)]
pub extern "C" fn rust_entropy_witness(ready:i32)->i32{
 if ready!=0&&ready!=1{return 10;}
 if dunit_random::try_fill_bytes(&mut []).is_err(){return 11;}
 let mut buffer=[SENTINEL;N+GUARD*2];
 let status=dunit_random::try_fill_bytes(&mut buffer[GUARD..GUARD+N]);
 if ready==0 {
  if status!=Err(EAGAIN){return 12;}
  if buffer.iter().any(|&b|b!=SENTINEL){return 13;}
 } else {
  if status.is_err(){return 14;}
  if buffer[..GUARD].iter().chain(buffer[GUARD+N..].iter()).any(|&b|b!=SENTINEL){return 15;}
  if buffer[GUARD..GUARD+N].chunks(4096).any(|chunk|chunk.iter().all(|&b|b==SENTINEL)){return 16;}
  let mut sample=[0;32];dunit_random::fill_bytes(&mut sample);sample.fill(0);
 }
 buffer.fill(0);0
}
#[unsafe(no_mangle)] pub extern "C" fn rust_exit_witness(status:i32)->! {dunit_exit::exit(status)}
