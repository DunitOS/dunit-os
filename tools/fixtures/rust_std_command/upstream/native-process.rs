// Native Dunit posix_spawn and waitpid only; no fork/exec fallback.
#[repr(C)]
struct SpawnActionsRaw {
    pad0:[c_int;2], actions:*mut c_void, pad:[c_int;16],
}
const _:()={
    assert!(core::mem::size_of::<SpawnActionsRaw>()==80&&core::mem::align_of::<SpawnActionsRaw>()==8
        &&core::mem::offset_of!(SpawnActionsRaw,actions)==8);
};
unsafe extern "C" {
    fn posix_spawn(p:*mut c_int,path:*const c_char,fa:*const SpawnActionsRaw,attr:*const c_void,
                   argv:*const *mut c_char,envp:*const *mut c_char)->c_int;
    fn posix_spawn_file_actions_init(fa:*mut SpawnActionsRaw)->c_int;
    fn posix_spawn_file_actions_destroy(fa:*mut SpawnActionsRaw)->c_int;
    fn posix_spawn_file_actions_addchdir_np(fa:*mut SpawnActionsRaw,path:*const c_char)->c_int;
    fn waitpid(pid:c_int,status:*mut c_int,options:c_int)->c_int;
    #[link_name="getpid"] fn c_getpid()->c_int;
}
fn eio()->io::Error{io::Error::from_raw_os_error(5)}
fn invalid()->io::Error{io::Error::from_raw_os_error(22)}
fn too_big()->io::Error{io::Error::from_raw_os_error(7)}
fn errno()->io::Error{
    let e=native::errno();
    io::Error::from_raw_os_error(if e==0{5}else{e})
}
fn pstatus(r:c_int)->io::Result<()>{
    if r==0{Ok(())}else if r>0{Err(io::Error::from_raw_os_error(r))}else{Err(eio())}
}
// The pinned C initializer writes only the actions pointer; do not assume_init
// the padding or pass this object by value as an initialized C aggregate.
struct Actions(MaybeUninit<SpawnActionsRaw>);
impl Actions {
    fn new()->io::Result<Self>{
        let mut a=MaybeUninit::uninit();
        pstatus(unsafe{posix_spawn_file_actions_init(a.as_mut_ptr())})?;
        Ok(Self(a))
    }
    fn chdir(&mut self,p:&Path)->io::Result<()>{
        if p.as_os_str().as_encoded_bytes().len()>255{return Err(too_big())}
        let a=self.0.as_mut_ptr();
        with_dunit_path(p,&|p|pstatus(unsafe{posix_spawn_file_actions_addchdir_np(a,p.as_ptr())}))
    }
}
impl Drop for Actions {
    fn drop(&mut self){
        let r=unsafe{posix_spawn_file_actions_destroy(self.0.as_mut_ptr())};
        if r!=0{rtabort!("Dunit spawn file-action destroy failed: {r}")}
    }
}
fn spawn_item(b:&[u8])->io::Result<CString>{
    if b.len()>128{return Err(too_big())}
    if core::str::from_utf8(b).is_err(){return Err(invalid())}
    CString::new(b).map_err(|_|invalid())
}
fn env_key(k:&OsStr)->io::Result<&[u8]>{
    let b=k.as_encoded_bytes();
    if b.is_empty()||b.contains(&0)||b.contains(&b'=')||core::str::from_utf8(b).is_err(){
        Err(invalid())
    }else{Ok(b)}
}
fn env_line(k:&OsStr,v:&OsStr)->io::Result<CString>{
    let k=env_key(k)?;let v=v.as_encoded_bytes();
    let n=k.len().checked_add(1).and_then(|n|n.checked_add(v.len())).ok_or_else(too_big)?;
    if n>128{return Err(too_big())}
    let mut b=Vec::with_capacity(n);b.extend_from_slice(k);b.push(b'=');b.extend_from_slice(v);
    spawn_item(&b)
}
fn pointers(v:&[CString])->Vec<*mut c_char>{
    let mut p:Vec<_>=v.iter().map(|s|s.as_ptr().cast_mut()).collect();
    p.push(ptr::null_mut());p
}
