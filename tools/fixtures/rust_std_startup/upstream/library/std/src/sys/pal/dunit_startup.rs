//! Dunit native musl startup. Kernel exec limits are part of the current ABI.
//! Runtime pointer capture is unsafe: caller supplies readable, CRT-owned
//! arrays/strings. Shape and bounded byte lengths are checked, not arbitrary
//! pointer validity. The immutable snapshot survives C argv/env mutations.
use alloc_crate::{boxed::Box, vec::Vec};
use core::{ffi::{c_char, CStr}, ptr, sync::atomic::{AtomicPtr, Ordering}};
pub const MAX_ITEMS: usize = 16;
pub const MAX_ITEM_BYTES: usize = 128;
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum StartupError { Invalid, TooBig, AlreadyInitialized }
pub struct StartupSnapshot { args: Vec<Vec<u8>>, environment: Vec<Vec<u8>> }
impl StartupSnapshot {
    pub fn args(&self) -> &[Vec<u8>] { &self.args }
    pub fn initial_environment(&self) -> &[Vec<u8>] { &self.environment }
    pub fn initial_env_value(&self, key: &[u8]) -> Option<&[u8]> {
        if !valid_key(key) { return None; }
        self.environment.iter().find_map(|line| {
            let pos=line.iter().position(|&b|b==b'=')?;
            if &line[..pos]==key { Some(&line[pos+1..]) } else { None }
        })
    }
}
unsafe fn copy_item(p: *const u8) -> Result<Vec<u8>, StartupError> {
    if p.is_null() { return Err(StartupError::Invalid); }
    let mut bytes=Vec::new();
    for i in 0..=MAX_ITEM_BYTES {
        // SAFETY: caller provides a readable C string with a terminating NUL.
        let b=unsafe { p.add(i).read() };
        if b==0 { return Ok(bytes); }
        if i==MAX_ITEM_BYTES { return Err(StartupError::TooBig); }
        bytes.push(b);
    }
    Err(StartupError::TooBig)
}
/// Safety: argc/argv/envp are the real readable CRT arrays, or an equivalent
/// fully backed trusted fixture. Valid argc requires argc+1 argv pointers;
/// envp must hold pointers through its NUL terminator, or MAX_ITEMS+1 if
/// deliberately testing excess entries. Each non-null pointer references a
/// readable NUL-terminated string. No pointers are retained.
pub unsafe fn capture(argc: isize, argv: *const *const u8, envp: *const *const u8) -> Result<StartupSnapshot, StartupError> {
    if argc <= 0 || argv.is_null() || envp.is_null() { return Err(StartupError::Invalid); }
    if argc as usize > MAX_ITEMS { return Err(StartupError::TooBig); }
    let mut args=Vec::with_capacity(argc as usize);
    for i in 0..argc as usize {
        args.push(unsafe { copy_item(argv.add(i).read()) }?);
    }
    if !unsafe { argv.add(argc as usize).read() }.is_null() { return Err(StartupError::Invalid); }
    let mut environment=Vec::new();
    for i in 0..=MAX_ITEMS {
        let p=unsafe { envp.add(i).read() };
        if p.is_null() { return Ok(StartupSnapshot { args, environment }); }
        if i==MAX_ITEMS { return Err(StartupError::TooBig); }
        environment.push(unsafe { copy_item(p) }?);
    }
    Err(StartupError::TooBig)
}
static STARTUP: AtomicPtr<StartupSnapshot> = AtomicPtr::new(ptr::null_mut());
/// Safety: same requirements as `capture`; called from CRT startup before
/// any Rust code that queries args. A successful snapshot is retained for
/// the lifetime of the process and published with acquire/release semantics.
pub unsafe fn initialize(argc: isize, argv: *const *const u8, envp: *const *const u8) -> Result<(), StartupError> {
    if !STARTUP.load(Ordering::Acquire).is_null() { return Err(StartupError::AlreadyInitialized); }
    let p=Box::into_raw(Box::new(unsafe { capture(argc, argv, envp) }?));
    match STARTUP.compare_exchange(ptr::null_mut(),p,Ordering::AcqRel,Ordering::Acquire) {
        Ok(_) => Ok(()),
        Err(_) => {
            // SAFETY: never published, exclusively owned by failed initializer.
            unsafe { drop(Box::from_raw(p)) };
            Err(StartupError::AlreadyInitialized)
        }
    }
}
pub fn startup() -> Option<&'static StartupSnapshot> {
    let p=STARTUP.load(Ordering::Acquire);
    // SAFETY: published objects are immutable and intentionally never freed.
    unsafe { p.as_ref() }
}
fn valid_key(key: &[u8]) -> bool { !key.is_empty() && !key.contains(&b'=') && !key.contains(&0) }
unsafe extern "C" { fn getenv(name: *const c_char) -> *const c_char; }
/// Current native environment lookup, distinct from the initial snapshot.
/// Safety: no concurrent C/Rust environment mutation while the returned
/// `getenv` pointer is being copied. Not yet a public std::env frontend.
pub unsafe fn live_getenv(key: &CStr) -> Option<Vec<u8>> {
    if !valid_key(key.to_bytes()) { return None; }
    let p=unsafe { getenv(key.as_ptr()) };
    if p.is_null() { None } else { Some(unsafe { CStr::from_ptr(p) }.to_bytes().to_vec()) }
}
