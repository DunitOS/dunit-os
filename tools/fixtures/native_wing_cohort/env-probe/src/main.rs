#![no_std]
#![no_main]

use core::panic::PanicInfo;
use dunit::{process::Child, time::Duration};
use libdunit::process::WingCohortLaunch;

const LAUNCHER: &str = "/app/wing-env-probe";
const ROLE: &str = "/system/libexec/wing-env-role";
const POISON: [&str; 13] = [
    "WING_UNREQUESTED=actual-inherited-value",
    "OPENSSL_CONF=/data/untrusted-openssl.cnf",
    "OPENSSL_MODULES=/data/untrusted-modules",
    "SSL_CERT_FILE=/data/untrusted-ca.pem",
    "SSL_CERT_DIR=/data/untrusted-ca",
    "GIO_MODULE_DIR=/data/untrusted-gio",
    "GIO_EXTRA_MODULES=/data/untrusted-extra",
    "GIO_USE_TLS=invalid-test-backend",
    "G_TLS_OPENSSL_CIPHER_LIST=invalid-test-cipher",
    "WEBKIT_TLS_CAFILE_PEM=/data/untrusted-ca.pem",
    "LD_LIBRARY_PATH=/data/untrusted-lib",
    "DUNIT_NET_ROOT=untrusted-metadata",
    "DUNIT_NET_COUNT=99",
];

fn mark(s: &str) { libdunit::println(s); }
fn check(ok: bool, cause: &str) {
    if !ok {
        mark("WING_ENV_FAIL");
        mark(cause);
        libdunit::exit(1);
    }
}
#[panic_handler]
fn panic(_: &PanicInfo) -> ! { mark("WING_ENV_FAIL panic"); libdunit::exit(101); }

fn local_pair() -> [u32; 2] {
    let mut fds=[u32::MAX; 2];
    let rc=libdunit::syscall6(libdunit::SYSCALL_LOCAL_SOCKET_PAIR, 64|128,
        fds.as_mut_ptr() as usize, 0, 0, 0, 0);
    check(rc==0 && fds[0]>=3 && fds[1]>=3 && fds[0]!=fds[1], "actual local pair");
    fds
}
fn finish(mut c: Child) {
    match c.wait_timeout(Duration::from_secs(10)) {
        Ok(Some(s)) => check(s.success(), "actual child did not exit zero"),
        _ => { let _=c.terminate_and_wait(); check(false,"actual child deadline/error"); }
    }
}

fn one_role(role: u32) {
    let a=local_pair(); let b=local_pair();
    let c = if role == 1 { Some(local_pair()) } else { None };
    let launch=match (role,c) {
        (1,Some(p)) => WingCohortLaunch::Ui([a[1],b[1],p[1]]),
        (2,None) => WingCohortLaunch::Web{core_id:101,peer_core_id:102,fds:[a[1],b[1]]},
        (3,None) => WingCohortLaunch::Network{core_id:102,peer_core_id:101,fds:[a[1],b[1]]},
        _ => {check(false,"invalid fixture role"); unreachable!();}
    };
    if role!=1 {
        let same=WingCohortLaunch::Web{core_id:101,peer_core_id:101,fds:[a[1],b[1]]};
        let reserved=WingCohortLaunch::Network{core_id:102,peer_core_id:u64::MAX-1,fds:[a[1],b[1]]};
        check(Child::spawn_private_wing_role(ROLE,same).is_err(),"same peer invalid");
        check(Child::spawn_private_wing_role(ROLE,reserved).is_err(),"reserved peer invalid");
        mark("WING_ENV invalid same or reserved selected peer rejected");
    }
    let child=Child::spawn_private_wing_role(ROLE,launch).unwrap_or_else(|_| {
        mark("WING_ENV_FAIL actual exact spawn"); libdunit::exit(2)
    });
    check(libdunit::close(a[1] as usize)==0 && libdunit::close(b[1] as usize)==0,
        "close own child-side endpoints");
    if let Some(p)=c { check(libdunit::close(p[1] as usize)==0,"close UI extra child end"); }
    let pid=libdunit::get_pid().to_le_bytes();
    check(libdunit::write(a[0] as usize,&pid)==pid.len() as isize,"actual private sender");
    finish(child);
    check(libdunit::close(a[0] as usize)==0 && libdunit::close(b[0] as usize)==0,
        "close own parent endpoints");
    if let Some(p)=c { check(libdunit::close(p[0] as usize)==0,"close UI extra parent end"); }
}

fn launcher() -> ! {
    check(libdunit::abi_query(3,1)==1,"actual launcher is unprivileged SpawnArgs child");
    for entry in POISON {
        let (key, value)=entry.split_once('=').unwrap();
        check(libdunit::getenv(key)==Some(value), "actual poisoned parent env missing");
    }
    mark("WING_ENV actual ordinary launcher inherited all 13 poison values");
    for role in 1..=3 { one_role(role); }
    mark("WING_ENV exact replacement actual three children reaped");
    libdunit::exit(0);
}

#[no_mangle]
pub extern "C" fn _start(argc:usize,argv:libdunit::RawArgv,envp:libdunit::RawEnvp)->! {
    libdunit::init_runtime(argc,argv,envp);
    if libdunit::arg(1)==Some("--actual-poison-parent") { launcher(); }
    let child=Child::spawn_with_env(LAUNCHER,&[LAUNCHER,"--actual-poison-parent"],&POISON)
        .unwrap_or_else(|_| {mark("WING_ENV_FAIL launch poison");libdunit::exit(2)});
    finish(child);
    mark("WING_ENV_PASS ordinary parent actual env replaced not inherited");
    libdunit::exit(0)
}
