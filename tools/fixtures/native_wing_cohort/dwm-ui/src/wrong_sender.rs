#![no_std]
#![no_main]
//! Separate default-OFF developer-only ordinary wrong-Bootstrap sender.
//! No role FDs, no NET scope, unchanged GUI-v1 bytes.
use core::panic::PanicInfo;
use dunit_socket_abi::{Options,PROTO_TCP,VERSION_V2};
use libdunit as sys;
use gui_protocol_v1::control::Bootstrap;
const SEALED:&str="/system/libexec/wing-bootstrap-wrong-sender";
fn check(ok:bool) { if !ok {sys::println("WING_DWM_WRONG_SENDER_FAIL");sys::exit(1)} }
#[panic_handler] fn panic(_: &PanicInfo)->!{sys::println("WING_DWM_WRONG_SENDER_FAIL panic");sys::exit(101)}
fn pid(i:usize)->u32 {
    let s=sys::arg(i).unwrap_or("");
    let v=s.parse::<u32>().ok().filter(|&p|p>1 && p!=u32::MAX).unwrap_or(0);
    check(v>1 && !s.starts_with('0') && s.bytes().all(|c|c.is_ascii_digit()));
    v
}
#[no_mangle] pub extern "C" fn _start(argc:usize,argv:sys::RawArgv,env:sys::RawEnvp)->! {
    sys::init_runtime(argc,argv,env);
    check(sys::process_launch_state_v1()==sys::PROCESS_LAUNCH_ORDINARY as isize);
    check(argc==3 && sys::arg(0)==Some(SEALED));
    let (ui,dwm,own)=(pid(1),pid(2),sys::get_pid());
    check(ui!=dwm && ui!=own && dwm!=own && (3..1024).all(|fd|sys::syscall3(sys::SYSCALL_FCNTL,fd,0,0)==sys::EBADF));
    check(sys::getenv("DUNIT_NET_ROOT").is_none_or(|v|v.is_empty()));
    let net=sys::net_socket_open(0,PROTO_TCP,&Options::encode_version(VERSION_V2));
    if net>=0 {let _=sys::close(net as usize);}
    check(matches!(net,sys::EACCES|sys::EPERM|sys::EBADF));
    let forged=Bootstrap{compositor:dwm,client:0x7777}.encode();
    let self_claim=Bootstrap{compositor:own,client:0x7778}.encode();
    check(sys::ipc_send(ui,&forged)==8 && sys::ipc_send(ui,&self_claim)==8);
    sys::println("WING_DWM_WRONG_SENDER actual forged DWM claim and authenticated wrong self-claim sent");
    sys::exit(0)
}
