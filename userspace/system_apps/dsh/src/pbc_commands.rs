//! Operator commands carried only over a typed private local packet endpoint.
use alloc::format;
use core::sync::atomic::{AtomicU32,Ordering};
use super::{command_line,out,pbc_control};
static FD:AtomicU32=AtomicU32::new(u32::MAX);
pub(super) fn available()->bool{FD.load(Ordering::Relaxed)!=u32::MAX}
/// Use the same decoded first word as ordinary shell execution. Quoting or
/// spacing a search flag must not convert discovery into a broker request.
pub(super) fn should_dispatch(rest:&str)->bool{
    available() && command_line::words(rest).ok()
        .and_then(|words|words.first().map(|verb|pbc_control::operator_verb(verb)))
        .unwrap_or(false)
}
pub(super) fn start(){
    if libdunit::argc()!=2{return;}
    let Some(fd)=libdunit::arg(1).and_then(|v|v.strip_prefix("--pbc-control-fd=")).and_then(|v|v.parse::<u32>().ok()).filter(|v|*v>=3&&*v<1024) else{return;};
    let mut info=[0u32;8];
    let raw=libdunit::syscall6(libdunit::SYSCALL_LOCAL_PACKET_OP,0,fd as usize,info.as_mut_ptr() as usize,32,0,0);
    if raw==0&&info[0]==1&&info[1]==32&&info[2]==1&&info[3]>=pbc_control::MAX_REQUEST as u32&&info[5]&8!=0 {
        FD.store(fd,Ordering::Relaxed);
    }
}
pub(super) fn command(rest:&str){
    let fd=FD.load(Ordering::Relaxed) as usize;
    let words=match command_line::words(rest){Ok(v)=>v,Err(_)=>{out("pbc: invalid arguments\n");return;}};
    let request=words.join(" ");
    if pbc_control::parse(request.as_bytes()).is_err(){out("pbc: use -i bzip2 [--binary] | -i zlib | run bzip2 -h | run PACKAGE [-h] --head HEAD | init | stage INPUT pbc-stage-NAME MANIFEST_PIN | select/rollback STAGE MANIFEST_PIN HEAD | current HEAD | reconcile BEFORE AFTER\n");return;}
    let mut sent=false;
    for _ in 0..1000{let n=libdunit::write(fd,request.as_bytes());if n==libdunit::EAGAIN{libdunit::sleep_ms(10);continue;}sent=n==request.len() as isize;break;}
    if !sent{out("pbc: request not sent; no retry\n");return;}
    loop {let mut data=[0u8;256];let n=libdunit::read(fd,&mut data);
        if n==libdunit::EAGAIN{libdunit::sleep_ms(10);continue;}
        if n<=0||n as usize>data.len(){out("pbc: result unavailable; inspect current trusted head\n");return;}
        let Ok(text)=core::str::from_utf8(&data[..n as usize])else{out("pbc: invalid result\n");return;};
        if text=="PBC1 OK"{out("pbc: protected transaction completed; no OS activation\n");}
        else if let Some(reason)=text.strip_prefix("PBC1 ERR "){out(&format!("pbc: {}\n",reason));}
        else{out("pbc: invalid result\n");}return;
    }
}
