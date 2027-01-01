//! Actual native trusted entropy. Error means caller must discard all bytes;
//! compatibility-only AT_RANDOM is never credited.
use crate::sys::pal::dunit_abi as native;
use core::ffi::{c_uint,c_void};
unsafe extern "C" { fn getrandom(buf:*mut c_void,len:usize,flags:c_uint)->isize; }
pub fn try_fill_bytes(mut bytes:&mut [u8])->Result<(),i32> {
    while !bytes.is_empty() {
        let request=bytes.len().min(4096);
        let got=unsafe {getrandom(bytes.as_mut_ptr().cast(),request,0)};
        if got<0 {
            let code=native::errno();
            if code==native::EINTR {continue;}
            return Err(if code==0 {native::EIO} else {code});
        }
        let count=got as usize;
        if count==0 || count>request {return Err(native::EIO);}
        bytes=&mut bytes[count..];
    }
    Ok(())
}
pub fn fill_bytes(bytes:&mut[u8]) {if let Err(code)=try_fill_bytes(bytes) {panic!("Dunit trusted entropy unavailable: native errno {code}");}}
