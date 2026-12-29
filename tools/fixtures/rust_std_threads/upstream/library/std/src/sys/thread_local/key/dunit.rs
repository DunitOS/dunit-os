//! Candidate adapter for upstream OS-key TLS; deliberately not selected yet.
use crate::sys::pal::dunit_threads as native;
use core::{ffi::c_void,mem};
pub type Key=native::Key;
pub fn create(dtor:Option<unsafe extern "C" fn(*mut u8)>)->Key {
    // The callback's pointer argument has the same C ABI as void*.
    let dtor=unsafe { mem::transmute::<Option<unsafe extern "C" fn(*mut u8)>,Option<unsafe extern "C" fn(*mut c_void)>>(dtor) };
    match native::create_key(dtor) {
        Ok(key)=>key,
        Err(_)=>rtabort!("native Dunit TLS key creation failed"),
    }
}
pub unsafe fn set(key:Key,value:*mut u8) {
    if unsafe { native::set_key(key,value.cast()) }.is_err() { rtabort!("native Dunit TLS set failed"); }
}
pub unsafe fn get(key:Key)->*mut u8 {
    unsafe { native::get_key(key) }.cast()
}
pub unsafe fn destroy(key:Key) {
    if unsafe { native::delete_key(key) }.is_err() { rtabort!("native Dunit TLS key deletion failed"); }
}
