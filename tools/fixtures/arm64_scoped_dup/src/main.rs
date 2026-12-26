//! Native Dup/dup2 over actual shared read-only OpenFile descriptions.
//! The grant must not duplicate or replace any standard stream.
#![no_std]
#![no_main]
use dunit::{fs::File, io::Read};
use libdunit::{self as d, EBADF, EFAULT, ENFILE};

fn check(ok: bool, code: i32) { if !ok { d::exit(code); } }
fn dup(old: usize, new: isize) -> isize { d::syscall2(d::SYSCALL_DUP,old,new as usize) }
fn cursor(fd: usize) -> isize { d::syscall3(d::SYSCALL_SEEK,fd,0,1) }
fn two(fd: usize, expected: &[u8;2], code: i32) {
    let mut bytes=[0u8;2];
    check(d::read(fd,&mut bytes)==2 && &bytes==expected,code);
}

#[dunit::main]
fn main() -> dunit::Result<()> {
    let identity=dunit::process::id();
    check(identity!=0,201);
    // Two distinct backend opens. The first SDK File stays owned until after
    // its local descriptor is duplicated/replaced; do not fabricate handles.
    let mut first=File::open("data")?;
    check(d::open("data",d::OPEN_READ)==4,202);
    let mut prefix=[0u8;2];
    check(first.read(&mut prefix)?==2 && &prefix==b"01",203);
    check(dup(3,-1)==5,204);
    two(5,b"23",205);
    check(cursor(3)==4 && cursor(4)==0,206);
    check(dup(3,4)==4 && cursor(4)==4,207);
    two(4,b"45",208);
    check(cursor(5)==6,209);
    check(dup(4,4)==4 && cursor(4)==6,210); // same slot, exact no-op
    check(dup(4,5)==5 && cursor(5)==6,211); // replacing an already-shared alias
    check(dup(3,6)==6 && cursor(6)==6,212);
    check(dup(6,6)==6,213); // full table self-dup still succeeds
    check(dup(3,-1)==ENFILE && d::open("data",d::OPEN_READ)==ENFILE,214);
    for fd in [0,1,2,7,1024, (1usize<<32)|3] {
        check(dup(fd,-1)==EBADF && dup(3,fd as isize)==EBADF,215);
    }
    let mut stat=[0xa5u8;16];
    check(d::syscall2(d::SYSCALL_FSTAT,5,stat.as_mut_ptr() as usize)==0
        && u64::from_le_bytes(stat[8..].try_into().unwrap())==16,216);
    check(d::write(5,b"forbidden")==EBADF && cursor(3)==6,217);

    first.close()?; // source slot closed; the actual shared description lives
    check(cursor(3)==EBADF && dup(3,6)==EBADF && cursor(6)==6,218);
    two(4,b"67",219);
    check(d::close(5)==0 && d::close(5)==EBADF,220);
    check(dup(6,-2)==3,221); // every negative newfd is lowest-free native dup
    two(3,b"89",222);
    // Opening the same name is a new description, unlike duplicating it.
    check(d::open("data",d::OPEN_READ)==5,223);
    two(5,b"01",224);
    check(cursor(6)==10 && cursor(5)==2,225);
    check(d::close(4)==0 && d::close(6)==0,226);
    two(3,b"AB",227); // original shared description's last local ref
    check(d::close(3)==0 && cursor(3)==EBADF,228);

    check(d::open("data",d::OPEN_READ)==3 && cursor(3)==0,229);
    check(dup(5,4)==4,230);
    two(4,b"23",231);
    check(cursor(5)==4 && cursor(3)==0,232);
    // Keep distinct described objects plus two aliases live at retirement.
    let mut actual=[0u8;16];
    check(d::read(3,&mut actual)==16 && &actual==b"0123456789ABCDEF",233);
    two(5,b"45",234);
    check(cursor(4)==6,235);
    // A real mapped prefix followed by an unmapped page. Checked Read
    // leaves the prefix intact on EFAULT but advances the shared cursor.
    let page=d::vm_map(0,4096,3,34);
    check(page>0,238);
    let edge=page as usize+4088;
    unsafe { (edge as *mut u64).write_volatile(0xaabb_ccdd_eeff_1122); }
    check(d::syscall3(d::SYSCALL_READ,5,edge,16)==EFAULT
        && unsafe {(edge as *const u64).read_volatile()}==0xaabb_ccdd_eeff_1122
        && cursor(4)==16 && cursor(5)==16,239);
    // Test actual protected input still independent and output still usable.
    let mut input=[0u8;6];
    check(d::read(0,&mut input)==6 && &input==b"stdin!" && d::read(0,&mut [0u8;1])==0,236);
    let mut out=[0u8;30];
    out[..4].copy_from_slice(b"DUP2");
    out[4..8].copy_from_slice(&identity.to_le_bytes());
    out[8..24].copy_from_slice(&actual);
    out[24..].copy_from_slice(&input);
    check(d::write(1,&out)==out.len() as isize && dunit::process::id()==identity,237);
    Ok(())
}
