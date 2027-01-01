//! Dunit process-local libc environment. The lock serializes Rust access;
//! foreign C mutation must obey std::env's unsafe contract.
#![forbid(unsafe_op_in_unsafe_fn)]
use core::ffi::{c_char,c_int,CStr};
use crate::{ffi::{OsStr,OsString},io,sync::{PoisonError,RwLock}};
use crate::sys::{FromInner,os_str::Buf,helpers::run_with_cstr,pal::{dunit_abi as native,dunit_startup}};
pub use super::common::Env;
unsafe extern "C" {
    static mut environ:*mut *mut c_char;
    #[link_name="setenv"] fn c_setenv(k:*const c_char,v:*const c_char,overwrite:c_int)->c_int;
    #[link_name="unsetenv"] fn c_unsetenv(k:*const c_char)->c_int;
}
static ENV_LOCK:RwLock<()>=RwLock::new(());
fn os(v:Vec<u8>)->OsString{OsString::from_inner(Buf::from_inner(v))}
fn valid(k:&[u8])->bool{!k.is_empty()&&!k.contains(&b'=')&&!k.contains(&0)}
fn err()->io::Error{let e=native::errno();io::Error::from_raw_os_error(if e==0{5}else{e})}
fn ok(r:c_int)->io::Result<()>{
    if r==0{Ok(())}else if r<0{Err(err())}else{Err(io::Error::from_raw_os_error(5))}
}
pub fn env()->Env{
    let _g=ENV_LOCK.read().unwrap_or_else(PoisonError::into_inner);
    let mut entries=Vec::new();
    let mut p=unsafe{environ};
    if !p.is_null(){
        loop{
            let item=unsafe{*p};
            if item.is_null(){break}
            let bytes=unsafe{CStr::from_ptr(item)}.to_bytes();
            if let Some(n)=bytes.iter().position(|&b|b==b'='){
                if valid(&bytes[..n]){
                    entries.push((os(bytes[..n].to_vec()),os(bytes[n+1..].to_vec())));
                }
            }
            p=unsafe{p.add(1)};
        }
    }
    Env::new(entries)
}
pub fn getenv(k:&OsStr)->Option<OsString>{
    let k=k.as_encoded_bytes();
    if !valid(k){return None}
    run_with_cstr(k,&|key|{
        let _g=ENV_LOCK.read().unwrap_or_else(PoisonError::into_inner);
        Ok(unsafe{dunit_startup::live_getenv(key)}.map(os))
    }).ok().flatten()
}
pub unsafe fn setenv(k:&OsStr,v:&OsStr)->io::Result<()>{
    let k=k.as_encoded_bytes();
    if !valid(k){return Err(io::Error::from_raw_os_error(22))}
    run_with_cstr(k,&|k|run_with_cstr(v.as_encoded_bytes(),&|v|{
        let _g=ENV_LOCK.write().unwrap_or_else(PoisonError::into_inner);
        ok(unsafe{c_setenv(k.as_ptr(),v.as_ptr(),1)})
    }))
}
pub unsafe fn unsetenv(k:&OsStr)->io::Result<()>{
    let k=k.as_encoded_bytes();
    if !valid(k){return Err(io::Error::from_raw_os_error(22))}
    run_with_cstr(k,&|k|{
        let _g=ENV_LOCK.write().unwrap_or_else(PoisonError::into_inner);
        ok(unsafe{c_unsetenv(k.as_ptr())})
    })
}
