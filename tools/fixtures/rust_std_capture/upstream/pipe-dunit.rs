//! Native owning Dunit pipe endpoint; no Unix descriptor identity.
#![forbid(unsafe_op_in_unsafe_fn)]
use core::ffi::c_int;
use crate::{io,mem};
use crate::io::{BorrowedCursor,IoSlice,IoSliceMut};
use crate::sys::pal::dunit_abi as native;
unsafe extern "C"{
    fn pipe2(fds:*mut c_int,flags:c_int)->c_int;
    fn fcntl(fd:c_int,cmd:c_int,...)->c_int;
    fn close(fd:c_int)->c_int;
}
const O_CLOEXEC:i32=0o2000000;
pub(crate) const O_NONBLOCK:i32=0o4000;
const F_GETFL:i32=3;
const F_SETFL:i32=4;
const F_DUPFD_CLOEXEC:i32=1030;
const MAX_IO:usize=64*1024;
fn err()->io::Error{let e=native::errno();io::Error::from_raw_os_error(if e==0{5}else{e})}
fn eio()->io::Error{io::Error::from_raw_os_error(5)}
fn dup(fd:i32)->io::Result<i32>{
    let r=unsafe{fcntl(fd,F_DUPFD_CLOEXEC,3i64)};
    if r<0{Err(err())}else if r<3{rtabort!("Dunit F_DUPFD_CLOEXEC returned low fd")}else{Ok(r)}
}
#[derive(Debug)]
pub struct Pipe{fd:i32,read_end:bool}
impl Drop for Pipe{fn drop(&mut self){let _=unsafe{close(self.fd)};}}
impl Pipe{
    fn promote(mut self)->io::Result<Self>{
        if self.fd<3{
            let n=dup(self.fd)?;let old=mem::replace(&mut self.fd,n);let _=unsafe{close(old)};
        }Ok(self)
    }
    pub(crate) fn raw_fd(&self)->i32{self.fd}
    pub(crate) fn is_reader(&self)->bool{self.read_end}
    pub(crate) fn flags(&self)->io::Result<i32>{
        let n=unsafe{fcntl(self.fd,F_GETFL)};if n<0{Err(err())}else{Ok(n)}
    }
    pub(crate) fn set_flags(&self,flags:i32)->io::Result<()>{
        let r=unsafe{fcntl(self.fd,F_SETFL,i64::from(flags))};
        if r==0{Ok(())}else if r<0{Err(err())}else{Err(eio())}
    }
    pub fn try_clone(&self)->io::Result<Self>{Ok(Self{fd:dup(self.fd)?,read_end:self.read_end})}
    pub fn read(&self,b:&mut[u8])->io::Result<usize>{
        if !self.read_end{return Err(io::Error::from_raw_os_error(9))}
        let n=b.len().min(MAX_IO);native::read_fd(self.fd,&mut b[..n]).map_err(io::Error::from_raw_os_error)
    }
    pub fn read_buf(&self,b:BorrowedCursor<'_,u8>)->io::Result<()>{io::default_read_buf(|b|self.read(b),b)}
    pub fn read_vectored(&self,b:&mut[IoSliceMut<'_>])->io::Result<usize>{io::default_read_vectored(|b|self.read(b),b)}
    pub fn is_read_vectored(&self)->bool{false}
    pub fn read_to_end(&self,b:&mut Vec<u8>)->io::Result<usize>{let mut r=self;io::default_read_to_end(&mut r,b,None)}
    pub fn write(&self,b:&[u8])->io::Result<usize>{
        if self.read_end{return Err(io::Error::from_raw_os_error(9))}
        native::write_fd(self.fd,&b[..b.len().min(MAX_IO)]).map_err(io::Error::from_raw_os_error)
    }
    pub fn write_vectored(&self,b:&[IoSlice<'_>])->io::Result<usize>{io::default_write_vectored(|b|self.write(b),b)}
    pub fn is_write_vectored(&self)->bool{false}
}
impl io::Read for &Pipe{
    fn read(&mut self,b:&mut[u8])->io::Result<usize>{Pipe::read(*self,b)}
    fn read_buf(&mut self,b:BorrowedCursor<'_,u8>)->io::Result<()>{Pipe::read_buf(*self,b)}
}
pub fn pipe()->io::Result<(Pipe,Pipe)>{
    let mut f=[-1;2];let r=unsafe{pipe2(f.as_mut_ptr(),O_CLOEXEC)};
    if r<0{return Err(err())}
    if r!=0||f[0]<0||f[1]<0||f[0]==f[1]{rtabort!("Dunit pipe2 returned invalid descriptors")}
    let a=Pipe{fd:f[0],read_end:true};let b=Pipe{fd:f[1],read_end:false};
    Ok((a.promote()?,b.promote()?))
}
