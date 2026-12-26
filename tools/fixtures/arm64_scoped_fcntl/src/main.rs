//! Native Fcntl and actual regular read-only open descriptions.
//! The same SDK fixture also runs under full ordinary x86 Process dispatch.
#![no_std]
#![no_main]
use dunit::{fs::File, io::Read};
use libdunit::{self as d, EBADF, EINVAL, EFAULT, ENFILE, EOPNOTSUPP};

fn check(ok: bool, code: i32) { if !ok { d::exit(code); } }
fn control(fd: usize, cmd: usize, arg: usize) -> isize { d::syscall3(d::SYSCALL_FCNTL,fd,cmd,arg) }
fn dup(old: usize, new: usize) -> isize { d::syscall2(d::SYSCALL_DUP,old,new) }
fn cursor(fd: usize) -> isize { d::syscall3(d::SYSCALL_SEEK,fd,0,1) }
fn flags(fd: usize) -> isize { control(fd,0,0) }
fn status(fd: usize) -> isize { control(fd,2,0) }
fn two(fd: usize, expected: &[u8;2], code: i32) {
    let mut bytes=[0u8;2];
    check(d::read(fd,&mut bytes)==2 && &bytes==expected,code);
}

#[dunit::main]
fn main() -> dunit::Result<()> {
    let identity=dunit::process::id();
    check(identity!=0,201);
    let first=File::open("/work/data")?;
    check(flags(3)==0 && status(3)==1,202);
    check(control(3,1,1)==0 && flags(3)==1,203);
    check(control(3,1,2)==EINVAL && control(3,1,1usize<<32)==EINVAL && flags(3)==1,204);
    check(control(3,5,5)==5 && flags(5)==1 && status(5)==1,205);
    check(control(3,4,0)==4 && flags(4)==0 && status(4)==1,206);
    check(control(5,1,0)==0 && flags(5)==0 && flags(3)==1,207);
    check(control(5,3,2|16|64)==0 && status(3)==81 && status(4)==81 && status(5)==81,208);
    // Status change cannot grant WRITE or alter the existing offset.
    check(d::write(5,b"forbidden")<0 && cursor(3)==0,209);
    two(3,b"01",210);
    two(4,b"23",211);
    check(cursor(5)==4,212);
    check(control(4,3,0)==0 && status(3)==1 && status(4)==1 && status(5)==1,213);
    check(control(4,3,128)==EOPNOTSUPP && control(4,3,1usize<<32)==EOPNOTSUPP
        && control(4,42,0)==EOPNOTSUPP && status(5)==1,214);
    check(dup(3,3)==3 && flags(3)==1,215);
    check(control(4,1,1)==0 && flags(4)==1 && dup(3,4)==4 && flags(4)==0,216);
    check(dup(5,6)==6 && flags(6)==0 && cursor(6)==4,217);
    check(control(3,5,1024)==EINVAL && control(3,4,usize::MAX)==EINVAL,218);
    #[cfg(target_arch="aarch64")]
    {
        check(control(3,4,6)==ENFILE && control(3,4,7)==ENFILE && control(3,5,1023)==ENFILE,219);
        for fd in [0,1,2,7,1024,(1usize<<32)|3] {
            check(control(fd,0,0)==EBADF && control(fd,5,3)==EBADF,220);
        }
        check(control(3,1usize<<32,0)==EOPNOTSUPP && control(0,6,0)==EOPNOTSUPP,221);
    }
    #[cfg(target_arch="x86_64")]
    {
        // Genuine ordinary process has the full descriptor allocation range.
        check(control(3,4,7)==7 && flags(7)==0 && status(7)==1 && d::close(7)==0,219);
    }

    first.close()?;
    check(flags(3)==EBADF && control(3,5,3)==EBADF && cursor(5)==4,222);
    check(d::close(4)==0 && control(5,5,3)==3 && flags(3)==1,223);
    check(status(3)==1 && control(3,3,64)==0 && status(5)==65 && status(6)==65,224);
    check(d::open("/work/data",d::OPEN_READ)==4 && flags(4)==0 && status(4)==1 && cursor(4)==0,225);
    two(3,b"45",226);
    check(cursor(5)==6 && cursor(6)==6 && cursor(4)==0,227);
    check(d::close(5)==0 && flags(5)==EBADF && status(6)==65,228);
    let mut data=[0u8;16];
    check(d::read(4,&mut data)==16 && &data==b"0123456789ABCDEF",229);

    // Check an actual mapped prefix and unmapped adjacent page. The shared
    // cursor remains the real backend position even after a failed Read.
    let page=d::vm_map(0,4096,3,34);
    check(page>0,230);
    let edge=page as usize+4088;
    unsafe { (edge as *mut u64).write_volatile(0xaabb_ccdd_eeff_1122); }
    // Private allocator's known next page is vacant. Ordinary x86 can have
    // unrelated adjacent mappings; only the private case insists on EFAULT.
    #[cfg(target_arch="aarch64")]
    check(d::syscall3(d::SYSCALL_READ,6,edge,16)==EFAULT
        && unsafe {(edge as *const u64).read_volatile()}==0xaabb_ccdd_eeff_1122
        && cursor(3)==16 && cursor(6)==16 && status(6)==65,231);

    #[cfg(target_arch="aarch64")]
    {
        let mut input=[0u8;6];
        check(d::read(0,&mut input)==6 && &input==b"stdin!" && d::read(0,&mut [0u8;1])==0,232);
        let mut out=[0u8;30];
        out[..4].copy_from_slice(b"FCNT");
        out[4..8].copy_from_slice(&identity.to_le_bytes());
        out[8..24].copy_from_slice(&data);
        out[24..].copy_from_slice(&input);
        // Keep 3/6 same description + independent 4 live at registry retirement.
        check(d::write(1,&out)==out.len() as isize && dunit::process::id()==identity,233);
    }
    #[cfg(target_arch="x86_64")]
    {
        check(d::close(3)==0 && d::close(4)==0 && d::close(6)==0,232);
        let out=b"[NATIVE-FCNTL] actual flags, shared status, cursor, minimum dup, permissions and close OK\n";
        check(d::write(1,out)==out.len() as isize && dunit::process::id()==identity,233);
    }
    Ok(())
}
