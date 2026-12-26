//! Genuine installed V3 Data native syscall test. Two byte writes straddle
//! existing sectors; the private host can inject pre-write EIO on the second.
#![no_std]
#![no_main]
use libdunit::{self as d, EBADF, EIO};
const PATH: &str = "/persist/payload-barrier.bin";
fn check(ok: bool, code:i32) { if !ok { d::exit(code); } }
fn open(flags:usize)->usize {
    let fd=d::open(PATH,flags);
    check(fd>=3,201);
    fd as usize
}
fn emit(msg:&[u8]) { check(d::write(1,msg)==msg.len() as isize,239); }
fn seek(fd:usize,pos:usize) { check(d::syscall3(d::SYSCALL_SEEK,fd,pos,0)==pos as isize,202); }
fn verify(expected: [u8;2]) {
    let fd=open(d::OPEN_READ);
    let mut bytes=[0u8;1024];
    check(d::read(fd,&mut bytes)==1024,211);
    check(bytes[..511].iter().all(|&b|b==b'A') && bytes[511..513]==expected && bytes[513..].iter().all(|&b|b==b'A'),212);
    check(d::close(fd)==0,213);
}
#[dunit::main]
fn main() -> dunit::Result<()> {
    let mode=d::arg(1).unwrap_or("");
    check(matches!(mode,"fsync"|"close"|"clean"|"success"),203);
    if mode=="clean" {
        verify(*b"AA");
        emit(b"[NATIVE-PAYLOAD] clean read/close left data unchanged\n");
        return Ok(());
    }
    let fd=open(d::OPEN_READ_WRITE);
    seek(fd,511);
    let result=d::write(fd,b"XY");
    let expected=if mode=="success" {
        check(result==2,204);
        check(d::syscall3(d::SYSCALL_SEEK,fd,0,1)==513,205);
        *b"XY"
    } else {
        check(result==EIO,206);
        check(d::syscall3(d::SYSCALL_SEEK,fd,0,1)==511,207);
        emit(b"[NATIVE-PAYLOAD] cross-sector Write returned EIO and preserved cursor\n");
        *b"XA"
    };
    if mode!="close" {
        check(d::fsync(fd)==0 && d::fsync(fd)==0,208);
        emit(b"[NATIVE-PAYLOAD] repeated explicit fsync returned success\n");
    }
    check(d::close(fd)==0 && d::close(fd)==EBADF,209);
    emit(b"[NATIVE-PAYLOAD] final Close returned success and consumed descriptor\n");
    verify(expected);
    emit(b"[NATIVE-PAYLOAD] exact file bytes and clean handles\n");
    // Host QMP counts the real transport barriers; syscall return alone is
    // not evidence of persistence. No physical power-fail claim is made.
    Ok(())
}
