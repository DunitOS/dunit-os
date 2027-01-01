//! Startup candidate for Dunit; does not opt into Unix or Linux PAL.
use crate::io;
use super::dunit_startup::{self, MAX_ITEMS};
// SAFETY: called once by Rust runtime from native musl CRT.
// Dunit's current native profile does not expose Unix SIGPIPE policy.
pub unsafe fn init(argc: isize, argv: *const *const u8, _sigpipe: u8) {
    if argc <= 0 || argc as usize > MAX_ITEMS || argv.is_null() {
        panic!("invalid Dunit CRT argc/argv");
    }
    let envp=unsafe { argv.add(argc as usize+1) };
    unsafe { dunit_startup::initialize(argc,argv,envp) }
        .unwrap_or_else(|e| panic!("invalid Dunit CRT startup: {e:?}"));
}
// Startup snapshot has process lifetime. No platform-owned resources are
// opened by this stage; thread/TLS runtime cleanup is not qualified yet.
pub unsafe fn cleanup() {}
pub fn unsupported<T>() -> io::Result<T> { Err(unsupported_err()) }
pub fn unsupported_err() -> io::Error { io::Error::UNSUPPORTED_PLATFORM }
pub fn abort_internal() -> ! { core::intrinsics::abort_immediate() }

#[path = "dunit_sync.rs"]
pub(crate) mod sync;
