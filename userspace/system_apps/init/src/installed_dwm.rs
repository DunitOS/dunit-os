//! Protected installed DWM supervisor. Kernel constructed exactly one sealed,
//! waitable compositor child; its seat is never this init's capability.
//! No GUI-to-PBC public broker, conventional service respawn, or raw privilege.
use alloc::format;
use libdunit as d;
use core::sync::atomic::Ordering;

pub(crate) const ARG:&str="--installed-dwm-supervisor-v1";
fn log(body:&str){super::emit(&format!("installed-dwm-supervisor-v1: {body}"));}

fn boot_child() -> Option<(usize,u32)> {
    let argc=d::argc();
    if argc==0{return None;}
    super::installed_policy::parse_dwm_child(argc,d::arg(0),d::arg(argc-1),d::get_pid())
}

pub(crate) fn run()->!{
    super::installed::ACTIVE.store(true,Ordering::Relaxed);
    let Some((argc,child))=boot_child()else{log("invalid boot arguments");d::exit(2)};
    let mut broker=match super::pbc_dispatch::from_boot_prefix(argc){
        Ok(Some(b))=>b,
        Ok(None)=>{log("protected boot grant missing");d::exit(2)},
        Err(e)=>{log(e);d::exit(2)},
    };
    // Wait is the existing direct-child authority: EAGAIN means the exact
    // child exists; ECHILD refuses an arbitrary PID. Neither the child PID
    // nor this private argv suffix grants a seat or a handle.
    log(&format!("supervising sealed compositor pid={child}"));
    loop{
        let mut status=d::WaitStatus::empty();
        match d::wait(child,&mut status){
            v if v==child as isize=>{
                broker.shutdown_network();
                log(&format!("compositor retired kind={} code={}",status.kind,status.code));
                // A sole boot-bound seat cannot safely be respawned into
                // another process. A failure requires explicit reboot.
                d::exit(if status.exited()&&status.code==0{0}else{3});
            }
            d::EAGAIN=>{
                broker.tick_network();
                d::sleep_ms(10);
            }
            _=>{
                log("compositor child unavailable; stopping services");
                broker.shutdown_network();
                d::exit(3);
            }
        }
    }
}
