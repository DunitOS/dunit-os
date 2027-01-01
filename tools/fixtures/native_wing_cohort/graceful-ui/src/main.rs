#![no_std]
#![no_main]
//! Actual native SDK-window graceful retirement fixture, not WebKit.
use core::panic::PanicInfo;
use dunit::{time::{Duration,Instant},window::{PixelFormat,Window,WindowEvent}};
use dunit_socket_abi::{Options,PROTO_TCP,VERSION_V2};
use libdunit::{self as sys,private_wing_dwm_fixture as wire};
use sys::wait_set::{self,Event,Interest,READ};

fn check(ok:bool,what:&str) {
    if !ok { sys::println("WING_DWM_UI_FIXTURE_FAIL");sys::println(what);sys::exit(1); }
}
#[panic_handler] fn panic(_: &PanicInfo)->!{sys::println("WING_DWM_UI_FIXTURE_FAIL panic");sys::exit(101)}
fn exact_env(env:sys::RawEnvp)->bool {
    let v=["DUNIT_NET_ROOT=","DUNIT_NET_SUPERVISOR=","DUNIT_NET_COUNT="];
    !env.is_null() && (0..v.len()).all(|i| unsafe { sys::env_get(env,i) }==Some(v[i]))
        && unsafe { (*env.add(v.len())).is_null() }
}
fn local(fd:usize)->bool {
    let mut b=[0u8;32];
    let rc=sys::syscall3(sys::SYSCALL_FCNTL,fd,1,1);
    let q=sys::syscall6(sys::SYSCALL_LOCAL_PACKET_OP,0,fd,b.as_mut_ptr() as usize,b.len(),0,0);
    let field=|i:usize|u32::from_le_bytes(b[i*4..i*4+4].try_into().unwrap());
    rc==0 && q==0 && field(0)==1 && field(1)==32 && field(2)==1
       && field(3)==4096 && field(4)==8 && field(5)&25==25
       && field(5)&!31==0 && field(6)==0 && field(7)==0
}
fn no_net() -> bool {
    let v=sys::net_socket_open(0,PROTO_TCP,&Options::encode_version(VERSION_V2));
    if v>=0 { let _=sys::close(v as usize); return false; }
    matches!(v,sys::EACCES|sys::EPERM|sys::EBADF)
}
fn packet(op:u16,web:u64,net:u64)->[u8;40] {
    let mut b=[0u8;40];b[..4].copy_from_slice(b"WNGC");b[4..6].copy_from_slice(&1u16.to_le_bytes());
    b[6..8].copy_from_slice(&op.to_le_bytes());b[8..16].copy_from_slice(&web.to_le_bytes());
    b[16..24].copy_from_slice(&net.to_le_bytes());b
}
fn recv(fd:u32,b:&mut[u8])->isize {
    let interest=Interest::descriptor(fd,READ,0);
    let mut event=[Event::default()];
    if wait_set::wait(&[interest],&mut event,10_000_000_000)!=Ok(1) { return sys::EAGAIN; }
    sys::read(fd as usize,b)
}
fn same(fd:u32,expected:&[u8])->bool {
    let mut b=[0u8;64];let n=recv(fd,&mut b);
    n==expected.len() as isize && b[..expected.len()]==*expected
}
fn u32at(b:&[u8],i:usize)->u32 {u32::from_le_bytes(b[i..i+4].try_into().unwrap())}
fn ready(fd:u32)->Option<[u8;40]> {
    let mut b=[0u8;40];if recv(fd,&mut b)!=40{return None;}
    (b[..24]==packet(2,101,102)[..24] && u32at(&b,24)>1 && u32at(&b,28)>1
      && u32at(&b,24)!=u32at(&b,28) && b[32..].iter().all(|&v|v==0)).then_some(b)
}

#[no_mangle] pub extern "C" fn _start(argc:usize,argv:sys::RawArgv,env:sys::RawEnvp)->! {
    sys::init_runtime(argc,argv,env);
    check(sys::process_launch_state_v1()==sys::PROCESS_LAUNCH_ORDINARY as isize,"actual ordinary selected UI launch");
    check(argc==3 && sys::arg(0)==Some(wire::UI) && sys::arg(1)==Some(wire::UI_ARG) && exact_env(env),"exact private DWM argv/env");
    let expected=sys::arg(2).unwrap_or("");
    let pid=expected.parse::<u32>().ok().filter(|&p|p>1 && p!=u32::MAX && p!=sys::get_pid());
    check(pid.is_some() && !expected.starts_with('0') && expected.bytes().all(|c|c.is_ascii_digit()),"canonical real DWM metadata");
    #[cfg(feature="one-web-transition")] let last=23;
    #[cfg(not(feature="one-web-transition"))] let last=22;
    check((20..=last).all(local) && (3..1024).filter(|fd|!(20..=last).contains(fd)).all(|fd|sys::syscall3(sys::SYSCALL_FCNTL,fd,0,0)==sys::EBADF),"only selected typed UI endpoints");
    check(no_net(),"no direct network grant");
    #[cfg(not(feature="one-web-transition"))]
    sys::println("WING_DWM_UI_FIXTURE actual own three typed UI endpoints; report absent; network denied");
    #[cfg(feature="one-web-transition")]
    sys::println("WING_REPLACEMENT_FIXTURE actual four typed UI endpoints; report absent; network denied");
    let connection=Window::connect_private_wing(PixelFormat::Argb8888,pid.unwrap()).unwrap_or_else(|_|{ check(false,"actual expected DWM SDK connect");unreachable!() });
    check(connection.screen_info().is_some(),"actual DWM ScreenInfo");
    let mut window=connection.create(480,240).unwrap_or_else(|_|{check(false,"actual surface creation");unreachable!()});
    check(window.draw(|frame| {
        let (w,h)=frame.size();let pixels=frame.pixels_mut();
        for y in 0..h as usize { for x in 0..w as usize {
            pixels[y*w as usize+x]=if x < w as usize/2 {0xff176c9c} else {0xffeb9a24};
        } }
    }).is_ok(),"actual SDK draw/frame callback");
    sys::println("WING_DWM_UI_FIXTURE actual SDK ARGB draw and acknowledged frame");
    check(sys::write(20,&packet(1,101,102))==40,"actual select request");
    let mut started=ready(20).unwrap_or_else(||{check(false,"actual selected auxiliaries");unreachable!()});
    check(sys::write(21,b"UI-WEB")==6 && sys::write(22,b"UI-NET")==6
        && same(21,b"WEB-UI") && same(22,b"NET-UI"),"actual auxiliary data replies");
    #[cfg(any(not(feature="one-web-transition"),feature="scoped-pair-no-swap"))] let (web_fd,web_core)=(21,101);
    #[cfg(all(feature="one-web-transition",not(feature="scoped-pair-no-swap")))] let (web_fd,web_core)={
        let old_pid=u32at(&started,24); let net_pid=u32at(&started,28);
        check(sys::write(20,&packet(8,103,102))==40,"request sole replacement");
        let mut next=[0;40];check(recv(20,&mut next)==40,"real candidate start reply");
        let fresh=u32at(&next,24);let mut expected=packet(9,103,102);
        expected[24..28].copy_from_slice(&fresh.to_le_bytes());expected[28..32].copy_from_slice(&net_pid.to_le_bytes());
        check(next==expected && fresh>1 && fresh!=u32::MAX && fresh!=old_pid && fresh!=net_pid,"same actual Network and distinct new Web");
        check(sys::write(23,b"UI-WEB")==6 && same(23,b"WEB-UI"),"real new peer identity and new UI endpoint");
        check(sys::write(21,b"PREPARE")==7 && same(21,b"PREPARED"),"old child prepared; same existing UI endpoint");
        // Fixture's explicit handover, not main-frame WebKit commit.
        check(sys::write(20,&packet(10,103,102))==40,"actual fixture handover");
        let mut owner=expected;owner[6..8].copy_from_slice(&12u16.to_le_bytes());owner[24..28].copy_from_slice(&old_pid.to_le_bytes());
        check(same(20,&owner),"real old PID bound to COMMIT_READY");
        check(sys::write(21,b"SHUTDOWN")==8,"normal shutdown exact old Web");owner[6..8].copy_from_slice(&11u16.to_le_bytes());
        check(same(20,&owner),"PID1 acknowledged old's real zero wait");
        check(sys::write(22,b"STILL-NET")==9 && same(22,b"SAME-NET"),"same Network live after old Web peer EOF");
        started=next;sys::println("WING_REPLACEMENT_FIXTURE actual transitioned peer exchange; PID1 old reap confirmed; unchanged Network still live");
        (23,103)
    };
    sys::println("WING_DWM_UI_FIXTURE actual selected Web/Network replies; awaits real close input");
    let start=Instant::now().unwrap_or_else(|_|sys::exit(1));
    loop {
        check(start.elapsed().is_ok_and(|d|d<Duration::from_secs(10)),"real close input deadline");
        match window.next_event(Duration::from_millis(100)) {
            Ok(Some(WindowEvent::CloseRequested))=>break,
            Ok(_)=>{},
            Err(_)=>{check(false,"actual SDK close event");}
        }
    }
    sys::println("WING_DWM_UI_FIXTURE actual DWM close request");
    // These are actual fixture-specific protocol requests on the initial
    // two authenticated selected role sockets. They are NOT WebKit IPC.
    check(sys::write(web_fd,b"PREPARE")==7 && sys::write(22,b"PREPARE")==7
        && same(web_fd as u32,b"PREPARED") && same(22,b"PREPARED"),"both actual role prepare replies");
    sys::println("WING_GRACE_FIXTURE both exact selected role prepare replies received");
    check(sys::write(20,&packet(6,web_core,102))==40,"actual graceful request");
    started[6..8].copy_from_slice(&7u16.to_le_bytes());
    check(same(20,&started),"actual GRACEFUL_READY preserves STARTED identities");
    sys::println("WING_GRACE_FIXTURE authenticated READY matched both actual STARTED PIDs");
    #[cfg(not(feature="negative-net-exit"))]
    {
        check(sys::write(web_fd,b"SHUTDOWN")==8 && sys::write(22,b"SHUTDOWN")==8,"actual direct shutdown of both roles");
        check(same(20,&packet(4,web_core,102)),"actual clean RETIRED receipt");
        sys::println("WING_GRACE_FIXTURE actual zero-status RETIRED received");
    }
    #[cfg(feature="negative-net-exit")]
    {
        // Leave the actual prepared Web role live. Actual Network returns 1;
        // supervisor must cancel that remaining Web, not declare clean.
        check(sys::write(22,b"SHUTDOWN")==8,"actual Network shutdown");
        let mut failed=packet(5,web_core,102);failed[32..36].copy_from_slice(&5u32.to_le_bytes());
        check(same(20,&failed),"actual MEMBER_EXIT FAILED receipt");
        failed[6..8].copy_from_slice(&4u16.to_le_bytes());
        check(same(20,&failed),"actual nonzero RETIRED receipt after cancellation");
        sys::println("WING_GRACE_FIXTURE actual nonzero Network retirement rejected; nonzero RETIRED received");
    }
    check(window.close().is_ok(),"actual SDK disconnect");
    check((20..=last).all(|fd|sys::close(fd)==0),"close owned role endpoints");
    #[cfg(not(feature="negative-net-exit"))]
    sys::println("WING_GRACE_FIXTURE_PASS actual GUI close and clean auxiliary retire");
    #[cfg(feature="negative-net-exit")]
    sys::println("WING_GRACE_FIXTURE_NEGATIVE_PASS actual failure retirement and GUI close");
    sys::exit(0)
}
