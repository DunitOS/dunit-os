//! Native existing Close/dup2/fsync on a genuine DunitFS Data partition.
//! A one-shot external block EIO is injected on publication, never data.
#![no_std]
#![no_main]
use libdunit::{self as d, EBADF, EIO};
const PATH:&str="/persist/close-probe.bin";
const SECOND:&str="/persist/close-secondary.bin";

fn check(ok:bool,code:i32) { if !ok { d::exit(code); } }
fn open(path:&str,flags:usize,code:i32)->usize {
    let fd=d::open(path,flags);
    check(fd>=3,code);
    fd as usize
}
fn read_exact(fd:usize,expected:&[u8;8],code:i32) {
    let mut buf=[0u8;8];
    check(d::read(fd,&mut buf)==8 && &buf==expected,code);
}
fn emit(msg:&[u8]) { check(d::write(1,msg)==msg.len() as isize,239); }
fn verify_repair() {
    // v3 keeps failed publication frozen and rejects a new mutator. The
    // already-supported read-only fsync may explicitly finish that publish.
    check(d::open(PATH,d::OPEN_READ_WRITE)==EIO,220);
    let read=open(PATH,d::OPEN_READ,221);
    read_exact(read,b"UPDATED!",222);
    check(d::fsync(read)==0 && d::close(read)==0,223);
    let writer=open(PATH,d::OPEN_READ_WRITE,224);
    read_exact(writer,b"UPDATED!",225);
    check(d::close(writer)==0,226);
}

#[dunit::main]
fn main() -> dunit::Result<()> {
    let mode=d::arg(1).unwrap_or("");
    check(matches!(mode,"before"|"fault"|"control"|"dup2"),201);
    let fd=open(PATH,d::OPEN_READ_WRITE,202);
    check(d::write(fd,b"UPDATED!")==8,203);
    if mode=="dup2" {
        let src=open(SECOND,d::OPEN_READ,204);
        // Replacement logically succeeds even if the displaced target's
        // final backend close encounters an EIO: it must not be rolled back.
        check(d::syscall2(d::SYSCALL_DUP,src,fd)==fd as isize,205);
        read_exact(fd,b"SECOND!!",206);
        check(d::syscall3(d::SYSCALL_SEEK,src,0,1)==8,207);
        verify_repair();
        check(d::close(src)==0 && d::close(fd)==0,208);
        emit(b"[NATIVE-CLOSE] dup2 replacement preserved despite displaced publication EIO; explicit fsync repaired\n");
    } else {
        let dup=d::syscall2(d::SYSCALL_DUP,fd,usize::MAX);
        check(dup>=3 && dup as usize!=fd,209);
        let dup=dup as usize;
        // First local alias retirement must not close/flush the backend.
        check(d::close(fd)==0,210);
        check(d::syscall3(d::SYSCALL_SEEK,dup,0,1)==8,211);
        let outcome=d::close(dup);
        if mode=="fault" {
            check(outcome==EIO,212);
            emit(b"[NATIVE-CLOSE] final actual close returned EIO\n");
        } else {
            check(outcome==0,213);
            if mode=="before" {
                emit(b"[NATIVE-CLOSE-BEFORE] final close returned false success before explicit fsync\n");
            } else {
                emit(b"[NATIVE-CLOSE] control final close succeeded\n");
            }
        }
        check(d::close(dup)==EBADF,214);
        if mode=="control" {
            let read=open(PATH,d::OPEN_READ,215);
            read_exact(read,b"UPDATED!",216);
            check(d::close(read)==0,217);
        } else {
            verify_repair();
            emit(b"[NATIVE-CLOSE] descriptor consumed; failed publication blocked writes; explicit fsync repaired\n");
        }
    }
    Ok(())
}
