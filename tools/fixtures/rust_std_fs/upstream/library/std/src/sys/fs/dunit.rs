//! Experimental Dunit-only filesystem adapter; not a Unix target identity.
#![forbid(unsafe_op_in_unsafe_fn)]
use core::{ffi::{c_char,c_int},mem::MaybeUninit};
use crate::{fmt,io,ffi::{CStr,OsString},fs::TryLockError,path::{Path,PathBuf}};
use crate::io::{BorrowedCursor,IoSlice,IoSliceMut,SeekFrom};
use crate::sys::{unsupported,time::SystemTime,pal::dunit_abi as native,helpers::run_path_with_cstr};
pub use crate::sys::fs::common::{Dir,ExtraHomeDirs,ExtraMediaDirs};

#[repr(C)]
struct Stat {
    dev:u64, ino:u64, nlink:u64, mode:u32, uid:u32, gid:u32, pad:u32,
    rdev:u64, size:i64, blksize:i64, blocks:i64, times:[[i64;2];3], unused:[i64;3],
}
const _:()={
    assert!(core::mem::size_of::<Stat>()==144&&core::mem::align_of::<Stat>()==8);
    assert!(core::mem::offset_of!(Stat,mode)==24&&core::mem::offset_of!(Stat,size)==48);
};
unsafe extern "C" {
    fn open(p:*const c_char,flags:c_int,...)->c_int;
    fn close(fd:c_int)->c_int;
    fn lseek(fd:c_int,off:i64,whence:c_int)->i64;
    fn ftruncate(fd:c_int,size:i64)->c_int;
    fn fsync(fd:c_int)->c_int;
    fn fdatasync(fd:c_int)->c_int;
    fn fcntl(fd:c_int,cmd:c_int,...)->c_int;
    fn fstat(fd:c_int,s:*mut Stat)->c_int;
    #[link_name="stat"] fn c_stat(p:*const c_char,s:*mut Stat)->c_int;
    #[link_name="lstat"] fn c_lstat(p:*const c_char,s:*mut Stat)->c_int;
    #[link_name="unlink"] fn c_unlink(p:*const c_char)->c_int;
    #[link_name="rmdir"] fn c_rmdir(p:*const c_char)->c_int;
    fn mkdir(p:*const c_char,mode:u32)->c_int;
}
const MAX_IO:usize=64*1024;
const MAX_PATH:usize=256;
const O_RDONLY:i32=0;
const O_WRONLY:i32=1;
const O_RDWR:i32=2;
const O_CREAT:i32=0o100;
const O_EXCL:i32=0o200;
const O_TRUNC:i32=0o1000;
const O_APPEND:i32=0o2000;
const O_CLOEXEC:i32=0o2000000;
const F_DUPFD_CLOEXEC:i32=1030;

fn err()->io::Error {
    let e=native::errno();
    io::Error::from_raw_os_error(if e==0{5}else{e})
}
fn ok(rc:i32)->io::Result<()> {
    if rc==0{Ok(())}else if rc<0{Err(err())}else{Err(io::Error::from_raw_os_error(5))}
}
fn fd(rc:i32)->io::Result<File>{if rc<0{Err(err())}else{Ok(File(rc))}}
fn bad()->io::Error{io::Error::from_raw_os_error(22)}
fn path<T>(p:&Path,f:&dyn Fn(&CStr)->io::Result<T>)->io::Result<T>{
    let b=p.as_os_str().as_encoded_bytes();
    if b.is_empty(){return Err(io::Error::from_raw_os_error(2))}
    if b.len()>MAX_PATH{return Err(io::Error::from_raw_os_error(36))}
    if core::str::from_utf8(b).is_err(){return Err(bad())}
    run_path_with_cstr(p,f)
}
#[derive(Clone,Debug)]
pub struct OpenOptions{read:bool,write:bool,append:bool,truncate:bool,create:bool,create_new:bool,pub(super) nofollow:bool}
impl OpenOptions{
    pub fn new()->Self{Self{read:false,write:false,append:false,truncate:false,create:false,create_new:false,nofollow:false}}
    pub fn read(&mut self,v:bool){self.read=v}
    pub fn write(&mut self,v:bool){self.write=v}
    pub fn append(&mut self,v:bool){self.append=v}
    pub fn truncate(&mut self,v:bool){self.truncate=v}
    pub fn create(&mut self,v:bool){self.create=v}
    pub fn create_new(&mut self,v:bool){self.create_new=v}
    pub fn nofollow(&mut self,v:bool){self.nofollow=v}
    fn flags(&self)->io::Result<i32>{
        let w=self.write||self.append;
        let mut fl=match(self.read,w){(true,false)=>O_RDONLY,(false,true)=>O_WRONLY,(true,true)=>O_RDWR,_=>return Err(bad())};
        if !w&&(self.create||self.create_new||self.truncate){return Err(bad())}
        if self.append&&self.truncate&&!self.create_new{return Err(bad())}
        if self.nofollow{return unsupported()}
        if self.append{fl|=O_APPEND}
        if self.create_new{fl|=O_CREAT|O_EXCL}else{
            if self.create{fl|=O_CREAT}
            if self.truncate{fl|=O_TRUNC}
        }
        Ok(fl|O_CLOEXEC)
    }
}
/// Own the native musl descriptor without selecting Unix or Linux std.
pub struct File(i32);
impl Drop for File{fn drop(&mut self){let _=unsafe{close(self.0)};}}
impl fmt::Debug for File{fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{f.debug_struct("File").field("fd",&self.0).finish()}}
impl File{
    pub fn open(p:&Path,o:&OpenOptions)->io::Result<Self>{
        let flags=o.flags()?;path(p,&|p|fd(unsafe{open(p.as_ptr(),flags,0o666u32)}))
    }
    pub fn file_attr(&self)->io::Result<FileAttr>{stat_call(|s|unsafe{fstat(self.0,s)})}
    pub fn fsync(&self)->io::Result<()>{ok(unsafe{fsync(self.0)})}
    pub fn datasync(&self)->io::Result<()>{ok(unsafe{fdatasync(self.0)})}
    pub fn truncate(&self,size:u64)->io::Result<()>{
        let n=i64::try_from(size).map_err(|_|bad())?;ok(unsafe{ftruncate(self.0,n)})
    }
    pub fn read(&self,b:&mut[u8])->io::Result<usize>{let n=b.len().min(MAX_IO);native::read_fd(self.0,&mut b[..n]).map_err(io::Error::from_raw_os_error)}
    pub fn read_buf(&self,b:BorrowedCursor<'_,u8>)->io::Result<()>{io::default_read_buf(|b|self.read(b),b)}
    pub fn read_vectored(&self,b:&mut[IoSliceMut<'_>])->io::Result<usize>{io::default_read_vectored(|b|self.read(b),b)}
    pub fn is_read_vectored(&self)->bool{false}
    pub fn write(&self,b:&[u8])->io::Result<usize>{native::write_fd(self.0,&b[..b.len().min(MAX_IO)]).map_err(io::Error::from_raw_os_error)}
    pub fn write_vectored(&self,b:&[IoSlice<'_>])->io::Result<usize>{io::default_write_vectored(|b|self.write(b),b)}
    pub fn is_write_vectored(&self)->bool{false}
    // An unbuffered descriptor has no userspace buffer to flush; sync is separate.
    pub fn flush(&self)->io::Result<()>{Ok(())}
    pub fn seek(&self,pos:SeekFrom)->io::Result<u64>{
        let (off,whence)=match pos{
            SeekFrom::Start(n)=>(i64::try_from(n).map_err(|_|bad())?,0),
            SeekFrom::Current(n)=>(n,1),SeekFrom::End(n)=>(n,2)};
        let n=unsafe{lseek(self.0,off,whence)};
        if n<0{Err(err())}else{Ok(n as u64)}
    }
    pub fn tell(&self)->io::Result<u64>{self.seek(SeekFrom::Current(0))}
    pub fn size(&self)->Option<io::Result<u64>>{
        match self.file_attr(){Ok(a) if a.kind.is_file()&&a.size!=0=>Some(Ok(a.size)),Ok(_)=>None,Err(e)=>Some(Err(e))}
    }
    pub fn duplicate(&self)->io::Result<File>{fd(unsafe{fcntl(self.0,F_DUPFD_CLOEXEC,0i64)})}
    pub fn lock(&self)->io::Result<()>{unsupported()}
    pub fn lock_shared(&self)->io::Result<()>{unsupported()}
    pub fn unlock(&self)->io::Result<()>{unsupported()}
    pub fn try_lock(&self)->Result<(),TryLockError>{Err(TryLockError::Error(io::Error::UNSUPPORTED_PLATFORM))}
    pub fn try_lock_shared(&self)->Result<(),TryLockError>{Err(TryLockError::Error(io::Error::UNSUPPORTED_PLATFORM))}
    pub fn set_permissions(&self,_:FilePermissions)->io::Result<()>{unsupported()}
    pub fn set_times(&self,_:FileTimes)->io::Result<()>{unsupported()}
}
#[derive(Copy,Clone,Debug,Eq,PartialEq,Hash)]
pub enum FileType{Regular,Directory,Device}
impl FileType{
    pub fn is_file(&self)->bool{*self==Self::Regular}
    pub fn is_dir(&self)->bool{*self==Self::Directory}
    pub fn is_symlink(&self)->bool{false}
}
#[derive(Clone,Debug)]
pub struct FileAttr{size:u64,kind:FileType}
impl FileAttr{
    pub fn size(&self)->u64{self.size}
    pub fn file_type(&self)->FileType{self.kind}
    pub fn perm(&self)->FilePermissions{FilePermissions{requested:None}}
    pub fn modified(&self)->io::Result<SystemTime>{unsupported()}
    pub fn accessed(&self)->io::Result<SystemTime>{unsupported()}
    pub fn created(&self)->io::Result<SystemTime>{unsupported()}
}
// The kernel does not expose real permission metadata. Never convert the
// synthesized musl compatibility mode into an access/authorization claim.
// readonly() is infallible upstream, so this restricted std explicitly
// diagnoses unsupported metadata instead of inventing a Boolean.
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct FilePermissions{requested:Option<bool>}
impl FilePermissions{
    pub fn readonly(&self)->bool{self.requested.expect("Dunit: filesystem permission metadata unavailable")}
    pub fn set_readonly(&mut self,v:bool){self.requested=Some(v)}
}
#[derive(Copy,Clone,Debug,Default)]
pub struct FileTimes{accessed:Option<SystemTime>,modified:Option<SystemTime>}
impl FileTimes{
    pub fn set_accessed(&mut self,t:SystemTime){self.accessed=Some(t)}
    pub fn set_modified(&mut self,t:SystemTime){self.modified=Some(t)}
}
fn stat_call(f:impl FnOnce(*mut Stat)->i32)->io::Result<FileAttr>{
    let mut s=MaybeUninit::<Stat>::zeroed();ok(f(s.as_mut_ptr()))?;
    let s=unsafe{s.assume_init()};
    let kind=match s.mode&0o170000{
        0o100000=>FileType::Regular,0o040000=>FileType::Directory,0o020000=>FileType::Device,
        _=>return Err(io::Error::from_raw_os_error(5))};
    let size=u64::try_from(s.size).map_err(|_|io::Error::from_raw_os_error(5))?;
    Ok(FileAttr{size,kind})
}
pub fn stat(p:&Path)->io::Result<FileAttr>{path(p,&|p|stat_call(|s|unsafe{c_stat(p.as_ptr(),s)}))}
pub fn lstat(p:&Path)->io::Result<FileAttr>{path(p,&|p|stat_call(|s|unsafe{c_lstat(p.as_ptr(),s)}))}
pub fn exists(p:&Path)->io::Result<bool>{
    match stat(p){Ok(_)=>Ok(true),Err(e) if matches!(e.kind(),io::ErrorKind::NotFound|io::ErrorKind::NotADirectory)=>Ok(false),Err(e)=>Err(e)}
}
#[derive(Debug)]
pub struct DirBuilder{}
impl DirBuilder{
    pub fn new()->Self{Self{}}
    pub fn mkdir(&self,p:&Path)->io::Result<()>{path(p,&|p|ok(unsafe{mkdir(p.as_ptr(),0o777u32)}))}
}
pub fn unlink(p:&Path)->io::Result<()>{path(p,&|p|ok(unsafe{c_unlink(p.as_ptr())}))}
pub fn rmdir(p:&Path)->io::Result<()>{path(p,&|p|ok(unsafe{c_rmdir(p.as_ptr())}))}
// These contracts remain unsupported, rather than approximating semantics.
pub struct ReadDir(!);
pub struct DirEntry(!);
impl Drop for ReadDir{fn drop(&mut self){self.0}}
impl Drop for DirEntry{fn drop(&mut self){self.0}}
impl ReadDir{pub fn dir(&self)->io::Result<Dir>{self.0}}
impl fmt::Debug for ReadDir{fn fmt(&self,_:&mut fmt::Formatter<'_>)->fmt::Result{self.0}}
impl Iterator for ReadDir{type Item=io::Result<DirEntry>;fn next(&mut self)->Option<Self::Item>{self.0}}
impl DirEntry{
    pub fn path(&self)->PathBuf{self.0}
    pub fn file_name(&self)->OsString{self.0}
    pub fn metadata(&self)->io::Result<FileAttr>{self.0}
    pub fn file_type(&self)->io::Result<FileType>{self.0}
}
pub fn readdir(_:&Path)->io::Result<ReadDir>{unsupported()}
pub fn rename(_:&Path,_:&Path)->io::Result<()>{unsupported()}
pub fn rename_noreplace(_:&Path,_:&Path)->io::Result<()>{unsupported()}
pub fn set_perm(_:&Path,_:FilePermissions)->io::Result<()>{unsupported()}
pub fn set_perm_nofollow(_:&Path,_:FilePermissions)->io::Result<()>{unsupported()}
pub fn set_times(_:&Path,_:FileTimes)->io::Result<()>{unsupported()}
pub fn set_times_nofollow(_:&Path,_:FileTimes)->io::Result<()>{unsupported()}
pub fn remove_dir_all(_:&Path)->io::Result<()>{unsupported()}
pub fn readlink(_:&Path)->io::Result<PathBuf>{unsupported()}
pub fn symlink(_:&Path,_:&Path)->io::Result<()>{unsupported()}
pub fn link(_:&Path,_:&Path)->io::Result<()>{unsupported()}
pub fn canonicalize(_:&Path)->io::Result<PathBuf>{unsupported()}
pub fn copy(_:&Path,_:&Path)->io::Result<u64>{unsupported()}
