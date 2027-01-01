#![no_std]
#![no_main]
//! Test-only export of a fresh volatile zlib archive, not a generic file reader.
extern crate alloc;
use alloc::{format, string::String};
use core::fmt::Write;
use dunit_tls_core::crypto::sha256;
use libdunit as d;
const ROOT: &str = "/tmp/pbc-build-zlib/zlib";
const FILES: [&str; 5] = [
    "system/include/zconf.h", "system/include/zlib.h", "system/lib/libz.a",
    "system/lib/pkgconfig/zlib.pc", "system/share/licenses/zlib/LICENSE",
];
fn line(s: String) -> Result<(), ()> {
    if d::write_stdout(&s) != s.len() as isize { return Err(()); }
    Ok(())
}
fn hex(bytes: &[u8]) -> String {
    let mut out=String::new();
    for byte in bytes { write!(out, "{byte:02x}").unwrap(); }
    out
}
fn audit() -> Result<(), ()> {
    for name in FILES {
        let path=format!("{ROOT}/{name}");
        let mut st=d::FileStat::default();
        if d::stat(&path,&mut st)!=0 || st.file_type!=d::FILE_TYPE_FILE ||
           st.size==0 || st.size as usize>512*1024 { return Err(()); }
        let bytes=d::read_binary_checked(&path,512*1024).map_err(|_|())?;
        if bytes.len()!=st.size as usize { return Err(()); }
        line(format!("ZLIB_NATIVE_FILE {name} {} {}\n",bytes.len(),hex(&sha256(&bytes))))?;
        if name=="system/lib/libz.a" {
            if !bytes.starts_with(b"!<arch>\n") { return Err(()); }
            for (i,chunk) in bytes.chunks(48).enumerate() {
                line(format!("ZLIB_NATIVE_ARCHIVE {:08x} {}\n",i*48,hex(chunk)))?;
            }
        }
    }
    line(String::from("ZLIB_NATIVE_AUDIT_END\n"))?;
    Ok(())
}
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { d::exit(2) }
#[no_mangle]
pub extern "C" fn _start(argc:usize,argv:d::RawArgv,envp:d::RawEnvp)->! {
    d::init_runtime(argc,argv,envp);
    if d::argc()!=1 || audit().is_err() { d::println("ZLIB_NATIVE_AUDIT_FAILED");d::exit(1); }
    d::exit(0)
}
