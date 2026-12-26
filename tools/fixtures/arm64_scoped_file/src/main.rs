//! Ordinary native SDK file API inside one explicit read-only authority.
//! Every positive operation uses a real independent backend description.
#![no_std]
#![no_main]
use dunit::{fs::{self, File, FileType, SeekFrom}, io::Read, Error};
use libdunit::{self as d, EBADF, EACCES, EINVAL, EFAULT, ENFILE, ENAMETOOLONG, EOPNOTSUPP};

fn check(ok: bool, code: i32) { if !ok { d::exit(code); } }
fn seek(fd: usize, offset: i64, whence: usize) -> isize {
    d::syscall3(d::SYSCALL_SEEK,fd,offset as usize,whence)
}
fn fstat(fd: usize, ptr: usize) -> isize { d::syscall2(d::SYSCALL_FSTAT,fd,ptr) }
fn stat_raw(path: &str, ptr: usize) -> isize {
    d::syscall3(d::SYSCALL_STAT,path.as_ptr() as usize,path.len(),ptr)
}
fn stat_wire(bytes: &[u8;16]) -> bool {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())==d::FILE_TYPE_FILE
        && bytes[4..8]==[0;4] && u64::from_le_bytes(bytes[8..].try_into().unwrap())==16
}

#[dunit::main]
fn main() -> dunit::Result<()> {
    let identity=dunit::process::id();
    check(identity!=0,201);
    let mut cwd=[0xa5;16];
    check(d::getcwd(&mut cwd)==5 && &cwd[..6]==b"/work\0",202);

    // High-level ordinary SDK File and path metadata. The second open may
    // name the same actual grant relative to another authorized directory.
    let mut a=File::open("data")?;
    check(d::chdir("nested")==0,203);
    let mut b=File::open("../data")?;
    let meta=a.metadata()?;
    check(meta.file_type==FileType::File && meta.len==16,204);
    let meta=fs::metadata("/work/data")?;
    check(meta.file_type==FileType::File && meta.len==16,205);
    let mut bytes=[0u8;3];
    check(a.read(&mut bytes)?==3 && &bytes==b"012",206);
    check(b.read(&mut bytes[..2])?==2 && &bytes[..2]==b"01",207);
    check(a.seek(SeekFrom::Start(6))?==6 && a.read(&mut bytes[..2])?==2 && &bytes[..2]==b"67",208);
    check(b.seek(SeekFrom::Current(0))?==2,209);
    check(a.seek(SeekFrom::End(-3))?==13 && a.read(&mut bytes)?==3 && &bytes==b"DEF",210);
    check(a.read(&mut bytes)?==0,211);
    a.close()?;
    b.close()?;
    check(d::chdir("..")==0,212);

    // Deny unrelated *existing* and absent names indistinguishably, even
    // inside the metadata subtree. Redirected input is not a path grant.
    for path in ["secret","missing","../outside/data","/app/native_scoped_file","/assets/grant-input.bin"] {
        check(d::open(path,d::OPEN_READ)==EACCES,213);
        let mut untouched=[0xa5;16];
        check(stat_raw(path,untouched.as_mut_ptr() as usize)==EACCES && untouched==[0xa5;16],214);
    }
    check(matches!(File::create("data"),Err(Error(EACCES))),215);
    check(d::open("data",d::OPEN_READ_WRITE)==EACCES
       && d::open("data",d::OPEN_READ|d::OPEN_CREATE)==EACCES,216);
    check(d::open("data",d::OPEN_READ|128)==EOPNOTSUPP
       && d::open("data",0)==EINVAL && d::open("data",d::OPEN_READ|(1usize<<32))==EINVAL,217);
    check(d::syscall3(d::SYSCALL_OPEN,0,257,d::OPEN_READ)==ENAMETOOLONG
       && d::syscall3(d::SYSCALL_OPEN,0,1,d::OPEN_READ)==EFAULT
       && d::open("data\0",d::OPEN_READ)==EINVAL,218);
    let invalid=[0xffu8];
    check(d::syscall3(d::SYSCALL_OPEN,invalid.as_ptr() as usize,1,d::OPEN_READ)==EINVAL,219);

    // Four actual additional descriptors, independent of global VFS IDs.
    let fds=[d::open("data",1),d::open("data",1),d::open("data",1),d::open("data",1)];
    check(fds==[3,4,5,6] && d::open("data",1)==ENFILE,220);
    let mut wire=[0xa5;16];
    check(fstat(3,wire.as_mut_ptr() as usize)==0 && stat_wire(&wire),221);
    wire=[0xa5;16];
    check(stat_raw("./data",wire.as_mut_ptr() as usize)==0 && stat_wire(&wire),222);
    check(fstat(3,0)==EFAULT && fstat(1024,0)==EBADF
        && fstat((1usize<<32)|3,wire.as_mut_ptr() as usize)==EBADF,223);
    check(seek(3,-1,0)==EINVAL && seek(3,0,3)==EINVAL && seek(3,0,1usize<<32)==EINVAL,224);
    check(d::write(3,b"forbidden")==EBADF && d::syscall3(d::SYSCALL_WRITE,3,0,1)==EBADF,225);
    check(d::read((1usize<<32)|3,&mut bytes)==EBADF && d::close(0)==EBADF,226);

    // Actual mapped writable prefix followed by an unmapped page. Both
    // stat encoders and Read's checked user copy must leave prefix intact.
    let page=d::vm_map(0,4096,3,34);
    check(page>0,227);
    let edge=page as usize+4088;
    unsafe { (edge as *mut u64).write_volatile(0xaabb_ccdd_eeff_1122); }
    check(fstat(3,edge)==EFAULT && stat_raw("data",edge)==EFAULT
        && unsafe {(edge as *const u64).read_volatile()}==0xaabb_ccdd_eeff_1122,228);
    check(seek(3,0,0)==0 && d::syscall3(d::SYSCALL_READ,3,edge,16)==EFAULT
        && unsafe {(edge as *const u64).read_volatile()}==0xaabb_ccdd_eeff_1122,229);
    // Existing Read semantics: backend cursor has already advanced on a
    // mapped-output failure; do not rewind a shared description.
    check(seek(3,0,1)==16,230);

    check(d::close(4)==0 && d::read(4,&mut bytes)==EBADF && d::close(4)==EBADF,231);
    check(d::open("data",1)==4,232); // real lowest-free slot, fresh identity/cursor
    check(d::read(4,&mut bytes)==3,233);
    check(&bytes==b"012",234);
    check(d::close(3)==0 && d::close(4)==0 && d::close(5)==0,235);
    // Intentionally leave actual slot 6 open until registry retirement.
    let mut actual=[0u8;16];
    check(d::read(6,&mut actual)==16 && &actual==b"0123456789ABCDEF",236);
    let mut input=[0u8;6];
    check(d::read(0,&mut input)==6 && &input==b"stdin!" && d::read(0,&mut[0u8;1])==0,237);
    let mut out=[0u8;30];
    out[..4].copy_from_slice(b"GRNT");
    out[4..8].copy_from_slice(&identity.to_le_bytes());
    out[8..24].copy_from_slice(&actual);
    out[24..].copy_from_slice(&input);
    check(d::write(1,&out)==out.len() as isize && dunit::process::id()==identity,238);
    Ok(())
}
