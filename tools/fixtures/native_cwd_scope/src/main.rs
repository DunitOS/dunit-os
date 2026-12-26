//! Real native cwd calls via the SDK. Same binary source tests the ordinary
//! x86 process and the explicitly authorized private ARM metadata subtree.
#![no_std]
#![no_main]
use libdunit::{self as d, EFAULT, EINVAL, ENAMETOOLONG, ENOENT, ENOTDIR};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { d::exit(201) }
fn check(ok: bool, code: i32) { if !ok { d::exit(code); } }
fn cwd(path: &[u8], code: i32) {
    let mut buf = [0xa5; 257];
    check(d::getcwd(&mut buf) == path.len() as isize, code);
    check(&buf[..path.len()] == path && buf[path.len()] == 0
        && buf[path.len()+1..].iter().all(|b| *b == 0xa5), code);
}

#[cfg(target_arch="x86_64")]
fn argv0_is(first: *const u8, value: &[u8]) -> bool {
    // All reads are bounded by the kernel's native NUL-terminated argv[0].
    for (i, byte) in value.iter().chain(core::iter::once(&0)).enumerate() {
        if unsafe { first.add(i).read() } != *byte { return false; }
    }
    true
}

#[cfg(target_arch="x86_64")]
fn child(expected_nested: bool) -> ! {
    if expected_nested { cwd(b"/work/nested",230); } else { cwd(b"/work",230); }
    check(d::chdir("/work/nested")==0,231);
    let fd=d::open("file",1);
    check(fd>=0,232);
    let mut read=[0u8;4];
    check(d::read(fd as usize,&mut read)==4 && &read==b"data",233);
    check(d::close(fd as usize)==0,234);
    d::exit(0)
}

#[cfg(target_arch="x86_64")]
fn spawn_child(action: Option<&str>, expected: Option<isize>) {
    let path="/app/native_cwd_scope";
    // Existing native SpawnArgs file-action 4 = child-only Chdir.
    let mut block=[0u8; 64];
    block[..6].copy_from_slice(b"child\0");
    let mut len=6;
    let encoded=if let Some(directory)=action {
        block[..7].copy_from_slice(b"nested\0");
        len=7;
        block[len..len+4].copy_from_slice(&4u32.to_le_bytes());
        block[len+20..len+24].copy_from_slice(&(directory.len() as u32).to_le_bytes());
        block[len+24..len+24+directory.len()].copy_from_slice(directory.as_bytes());
        (len+24+directory.len())|(1usize<<63)
    } else {len};
    let pid=d::syscall6(d::SYSCALL_SPAWN_ARGS,path.as_ptr() as usize,path.len(),
        block.as_ptr() as usize,encoded,1,len);
    if let Some(error)=expected {
        check(pid==error,239);
    } else {
        check(pid>0,235);
        use d::wait_set::{self, Event, Interest, EXITED};
        let mut ready=[Event::default()];
        check(wait_set::wait(&[Interest::process(pid as u32,7)],&mut ready,2_000_000_000)==Ok(1)
            && ready[0].events==EXITED && ready[0].data==0,240);
        let mut status=d::WaitStatus::empty();
        check(d::wait(pid as u32,&mut status)==pid && status.exited() && status.code==0,236);
    }
    cwd(b"/work",237);
}

#[no_mangle]
extern "C" fn _start(argc: usize, argv: usize, _envp: usize) -> ! {
    check(argc == 1 && argv != 0, 202);
    #[cfg(target_arch="x86_64")]
    {
        let first = unsafe { *(argv as *const *const u8) };
        if argv0_is(first,b"child") { child(false); }
        if argv0_is(first,b"nested") { child(true); }
        cwd(b"/",203);
        check(d::chdir("/work")==0,204);
    }
    cwd(b"/work",205);
    let mut tiny=[0xa5;5];
    check(d::getcwd(&mut tiny)==ENAMETOOLONG && tiny==[0xa5;5],206);
    check(d::syscall2(d::SYSCALL_GET_CWD,0,0)==EINVAL
        && d::syscall2(d::SYSCALL_GET_CWD,0,64)==EFAULT,207);

    let page=d::vm_map(0,4096,3,34);
    check(page>0,208);
    // Last path byte fits, terminator crosses into a genuinely unmapped page.
    let edge=page as usize+4091;
    unsafe { core::ptr::write_bytes(edge as *mut u8,0xa5,5); }
    check(d::syscall2(d::SYSCALL_GET_CWD,edge,6)==EFAULT,209);
    check(unsafe{core::slice::from_raw_parts(edge as *const u8,5)}==[0xa5;5],210);

    check(d::chdir("nested")==0,211);
    cwd(b"/work/nested",212);
    check(d::chdir("file")==ENOTDIR && d::chdir("missing")==ENOENT,213);
    check(d::syscall2(d::SYSCALL_CHDIR,0,257)==ENAMETOOLONG
        && d::syscall2(d::SYSCALL_CHDIR,0,1)==EFAULT,214);
    check(d::chdir("a\0b")==EINVAL,215);
    let invalid=[0xffu8];
    check(d::syscall2(d::SYSCALL_CHDIR,invalid.as_ptr() as usize,1)==EINVAL,216);
    cwd(b"/work/nested",217);
    check(d::chdir("./..//")==0,218);
    cwd(b"/work",219);
    check(d::chdir("")==0,220);
    #[cfg(target_arch="aarch64")]
    {
        check(d::chdir("..")==d::EACCES && d::chdir("/work-other")==d::EACCES
            && d::chdir("/work/../work-other")==d::EACCES,221);
        cwd(b"/work",222);
        let mut input=[0u8;6];
        check(d::read(0,&mut input)==6 && &input==b"cwd123",223);
        check(d::write(1,b"cwd scope PASS")==14,224);
    }
    #[cfg(target_arch="x86_64")]
    {
        spawn_child(None,None);
        spawn_child(Some("nested"),None);
        spawn_child(Some("missing"),Some(ENOENT));
        cwd(b"/work",238);
        d::println("[NATIVE-CWD] actual process, relative file lookup, inherited and child-only Chdir PASS");
    }
    d::exit(0)
}
