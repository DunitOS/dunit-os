#![feature(restricted_std)]
use std::{env,fs,io,path::{self,Path}};
use core::ffi::{c_char,c_int,CStr};
unsafe extern "C"{
    fn getenv(k:*const c_char)->*const c_char;
    fn setenv(k:*const c_char,v:*const c_char,n:c_int)->c_int;
}
fn main(){
    let saved=env::current_dir().unwrap();
    let dir=Path::new("/tmp/rust-env-stage8");
    fs::create_dir(dir).unwrap();
    env::set_current_dir(dir).unwrap();
    assert_eq!(env::current_dir().unwrap(),dir);
    assert_eq!(path::absolute("relative").unwrap(),dir.join("relative"));
    fs::write("relative",b"cwd actual").unwrap();
    assert_eq!(fs::read(dir.join("relative")).unwrap(),b"cwd actual");
    assert_eq!(env::set_current_dir("relative").unwrap_err().kind(),io::ErrorKind::NotADirectory);
    assert_eq!(env::set_current_dir("absent").unwrap_err().kind(),io::ErrorKind::NotFound);
    assert_eq!(env::set_current_dir("nul\0name").unwrap_err().kind(),io::ErrorKind::InvalidInput);
    assert_eq!(env::current_dir().unwrap(),dir);
    env::set_current_dir("..").unwrap();
    assert_eq!(env::current_dir().unwrap(),Path::new("/tmp"));
    env::set_current_dir(&saved).unwrap();
    fs::remove_file(dir.join("relative")).unwrap();
    fs::remove_dir(dir).unwrap();
    assert_eq!(env::current_dir().unwrap(),saved);

    let k="DUNIT_STAGE8_ROUNDTRIP";
    assert!(env::var_os(k).is_none());
    unsafe{env::set_var(k,"alpha=beta")};
    assert_eq!(env::var(k).unwrap(),"alpha=beta");
    let p=unsafe{getenv(c"DUNIT_STAGE8_ROUNDTRIP".as_ptr())};
    assert!(!p.is_null());
    assert_eq!(unsafe{CStr::from_ptr(p)}.to_bytes(),b"alpha=beta");
    let mut old=env::vars_os();
    unsafe{env::set_var(k,"new")};
    assert_eq!(old.find(|(n,_)|n==k).unwrap().1,"alpha=beta");
    assert_eq!(env::var(k).unwrap(),"new");
    let bytes=[0xffu8,b'=',b'X',0];
    assert_eq!(unsafe{setenv(c"DUNIT_STAGE8_BINARY".as_ptr(),bytes.as_ptr().cast(),1)},0);
    let v=env::var_os("DUNIT_STAGE8_BINARY").unwrap();
    assert_eq!(v.as_encoded_bytes(),&bytes[..3]);
    assert!(matches!(env::var("DUNIT_STAGE8_BINARY"),Err(env::VarError::NotUnicode(_))));
    assert_eq!(env::vars_os().find(|(k,_)|k=="DUNIT_STAGE8_BINARY").unwrap().1.as_encoded_bytes(),&bytes[..3]);
    unsafe{env::set_var("DUNIT_STAGE8_LONG","z".repeat(300));env::set_var("DUNIT_STAGE8_EMPTY","")};
    assert_eq!(env::var("DUNIT_STAGE8_LONG").unwrap().len(),300);
    assert_eq!(env::var("DUNIT_STAGE8_EMPTY").unwrap(),"");
    assert!(env::var_os("=").is_none());
    assert!(env::var_os("bad\0name").is_none());
    for key in [k,"DUNIT_STAGE8_BINARY","DUNIT_STAGE8_LONG","DUNIT_STAGE8_EMPTY"]{
        unsafe{env::remove_var(key)};
        assert!(env::var_os(key).is_none());
    }
    assert!(unsafe{getenv(c"DUNIT_STAGE8_ROUNDTRIP".as_ptr())}.is_null());
    println!("DUNIT_PUBLIC_RUST_ENV_PASS cwd=real relative=ok snapshot=owned c_interop=ok binary=3 local=300");
    std::process::exit(48);
}
