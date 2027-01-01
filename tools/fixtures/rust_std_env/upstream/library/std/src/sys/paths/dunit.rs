//! Current directory through the native Dunit musl ABI.
#![forbid(unsafe_op_in_unsafe_fn)]
use core::ffi::{c_char,c_int};
use crate::{io,path::{Path,PathBuf}};
use crate::sys::{pal::dunit_abi as native,path::{DUNIT_MAX_PATH,with_dunit_path}};
unsafe extern "C" {
    #[link_name="getcwd"] fn c_getcwd(buf:*mut c_char,n:usize)->*mut c_char;
    #[link_name="chdir"] fn c_chdir(path:*const c_char)->c_int;
}
fn err()->io::Error{
    let e=native::errno();
    io::Error::from_raw_os_error(if e==0{5}else{e})
}
pub fn getcwd()->io::Result<PathBuf>{
    let mut b=[0xff;DUNIT_MAX_PATH+1];
    let p=b.as_mut_ptr().cast();
    let returned=unsafe{c_getcwd(p,b.len())};
    if returned.is_null(){return Err(err())}
    if returned!=p{return Err(io::Error::from_raw_os_error(5))}
    let end=b.iter().position(|&x|x==0).ok_or_else(||io::Error::from_raw_os_error(5))?;
    let text=core::str::from_utf8(&b[..end]).map_err(|_|io::Error::from_raw_os_error(5))?;
    if !text.starts_with('/') {return Err(io::Error::from_raw_os_error(5))}
    Ok(PathBuf::from(text))
}
pub fn chdir(p:&Path)->io::Result<()>{
    with_dunit_path(p,&|p|{
        let rc=unsafe{c_chdir(p.as_ptr())};
        if rc==0{Ok(())}else if rc<0{Err(err())}else{Err(io::Error::from_raw_os_error(5))}
    })
}
