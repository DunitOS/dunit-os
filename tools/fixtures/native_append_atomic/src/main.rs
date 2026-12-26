//! Ordinary native SDK VFS append-error regression, real writable MemFS and
//! actual Process-owned duplicate descriptors. Opt-in external x86 test.
#![no_std]
#![no_main]
use libdunit::{self as d, EACCES, EFBIG, ENOENT};

fn check(ok: bool, code: i32) { if !ok { d::exit(code); } }
fn seek(fd:usize,pos:i64,whence:usize)->isize {
    d::syscall3(d::SYSCALL_SEEK,fd,pos as usize,whence)
}
fn truncate(fd:usize,len:usize)->isize { d::syscall2(d::SYSCALL_TRUNCATE,fd,len) }
fn append(fd:usize,on:bool)->isize { d::syscall3(d::SYSCALL_FCNTL,fd,3,if on {16} else {0}) }
fn size(fd:usize)->Option<usize> {
    let mut stat=d::FileStat::default();
    (d::syscall2(d::SYSCALL_FSTAT,fd,&mut stat as *mut _ as usize)==0).then_some(stat.size)
}
fn two(fd:usize,expected:&[u8;2],code:i32) {
    let mut data=[0u8;2];
    check(d::read(fd,&mut data)==2 && &data==expected,code);
}

#[dunit::main]
fn main() -> dunit::Result<()> {
    // Genuine read-only archive data may still be opened with a writable
    // description, but the backend rejects its mutation independently.
    // Explicit cap-only mode independently reproduces the size-limit
    // defect on a pre-fix kernel even if immutable-data verification stops.
    if d::arg(1) != Some("cap-only") {
        let immutable=d::open("/assets/append-immutable",d::OPEN_READ_WRITE);
        check(immutable>=3,201);
        let immutable=immutable as usize;
        check(append(immutable,true)==0 && seek(immutable,2,0)==2,202);
        check(d::write(immutable,b"x")==EACCES && seek(immutable,0,1)==2,203);
        two(immutable,b"23",204);
        check(d::close(immutable)==0,205);
    }

    const PATH:&str="/tmp/append-atomic-test";
    const MOVED:&str="/tmp/append-atomic-renamed";
    let fd=d::open(PATH,d::OPEN_READ_WRITE|d::OPEN_CREATE|32); // native EXCL
    check(fd>=3,206);
    let fd=fd as usize;
    check(d::write(fd,b"ABCDEFGH")==8,207);
    const CAP:usize=16*1024*1024;
    check(truncate(fd,CAP)==0 && size(fd)==Some(CAP),208);
    check(seek(fd,2,0)==2 && append(fd,true)==0,209);
    let other=d::syscall2(d::SYSCALL_DUP,fd,usize::MAX);
    check(other>=3 && other as usize!=fd,210);
    let other=other as usize;
    check(d::write(other,b"x")==EFBIG && seek(fd,0,1)==2 && seek(other,0,1)==2,211);
    check(size(fd)==Some(CAP),212);
    two(other,b"CD",213);
    check(seek(fd,0,1)==4 && truncate(other,8)==0 && size(fd)==Some(8),214);
    check(seek(other,0,1)==4,215);

    let independent=d::open(PATH,d::OPEN_READ_WRITE|d::OPEN_APPEND);
    check(independent>=3 && independent as usize!=fd && independent as usize!=other,216);
    let independent=independent as usize;
    check(seek(independent,0,0)==0 && d::write(other,b"IJ")==2 && seek(fd,0,1)==10,217);
    check(d::write(independent,b"KL")==2 && seek(independent,0,1)==12 && seek(other,0,1)==10,218);
    check(append(other,false)==0 && seek(fd,1,0)==1 && d::write(other,b"z")==1,219);
    check(size(fd)==Some(12) && seek(fd,0,1)==2 && seek(independent,0,1)==12,220);
    // Actual underlying inode survives namespace rename/unlink while owned
    // aliases still exist, and new append uses its actual current end.
    check(d::rename(PATH,MOVED)==0 && d::open(PATH,d::OPEN_READ)==ENOENT,221);
    let mut meta=d::FileStat::default();
    check(d::stat(MOVED,&mut meta)==0 && meta.size==12,222);
    check(d::unlink(MOVED)==0 && d::open(MOVED,d::OPEN_READ)==ENOENT,223);
    check(append(fd,true)==0 && d::write(fd,b"M")==1 && size(other)==Some(13),224);
    check(d::close(fd)==0 && seek(independent,0,0)==0,225);
    let mut data=[0u8;13];
    check(d::read(independent,&mut data)==13 && &data==b"AzCDEFGHIJKLM",226);
    check(seek(other,0,1)==13 && d::close(other)==0 && d::close(independent)==0,227);
    // Actual DevFS compatible seek/write for /dev/null is stateless.
    let null=d::open("/dev/null",d::OPEN_WRITE|d::OPEN_APPEND);
    check(null>=3 && d::write(null as usize,b"N")==1 && d::close(null as usize)==0,228);
    let out=b"[NATIVE-APPEND] immutable/EFBIG failure kept shared cursor, actual append/rename/unlink/device cleanup OK\n";
    check(d::write(1,out)==out.len() as isize,229);
    Ok(())
}
