#![no_std]
#![no_main]

//! Untrusted peer for the M3 shared-buffer capability-transfer test.
//!
//! `gui_server` allocates a zero-copy shared buffer, writes a marker pattern,
//! transfers a capability handle to this child process, and IPC-sends the
//! child's local handle number. This peer maps that handle, verifies it sees
//! the parent's bytes (proving the transferred capability aliases the same
//! physical frames), writes its own marker back, and acks. The parent then
//! reads the child's bytes — confirming bidirectional zero-copy sharing across
//! a process boundary via a transferred capability.

use core::panic::PanicInfo;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    libdunit::println("gui_shbuf_peer: PANIC");
    libdunit::exit(101)
}

// Installed DWM verifies this exact existing sealed marker before admitting
// its one seat process. The installed syscall front gate returns EPERM;
// ordinary Live reaches the display owner's EACCES check. No authority is
// inferred here: choose only the expected diagnostic errno, not a grant.
fn installed_dwm_marker() -> bool {
    const MARKER: &[u8] = b"DUNIT-DWM-V1\n";
    let fd=libdunit::open("/system/share/dunit-dwm.v1",libdunit::OPEN_READ);
    if fd<0{return false;}
    let fd=fd as usize;
    let mut bytes=[0u8;MARKER.len()+1];let mut done=0;
    while done<bytes.len(){
        let n=libdunit::read(fd,&mut bytes[done..]);
        if n<0 || n as usize>bytes.len()-done {let _=libdunit::close(fd);return false;}
        if n==0{break;}
        done+=n as usize;
    }
    libdunit::close(fd)==0 && &bytes[..done]==MARKER
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    // Message layout: [parent_pid: u32 LE][handle: u32 LE].
    let mut msg = [0u8; 8];
    if libdunit::ipc_recv_blocking(&mut msg, 0) != 8 {
        libdunit::println("gui_shbuf_peer: FAIL recv");
        libdunit::exit(1);
    }
    let parent = u32::from_le_bytes([msg[0], msg[1], msg[2], msg[3]]);
    let handle = u32::from_le_bytes([msg[4], msg[5], msg[6], msg[7]]);

    let mapped = libdunit::handle_map(handle, 0, 4096);
    if mapped <= 0 {
        libdunit::println("gui_shbuf_peer: FAIL map");
        libdunit::exit(2);
    }
    let ptr = mapped as usize as *mut u8;

    // Parent wrote 0xA5,0x5A at offsets 0,1 before the transfer.
    let seen_parent = unsafe {
        core::ptr::read_volatile(ptr) == 0xA5 && core::ptr::read_volatile(ptr.add(1)) == 0x5A
    };
    if !seen_parent {
        libdunit::println("gui_shbuf_peer: FAIL parent pattern");
        libdunit::exit(3);
    }

    // Write our own marker back for the parent to observe.
    unsafe {
        core::ptr::write_volatile(ptr.add(2), 0xC3);
        core::ptr::write_volatile(ptr.add(3), 0x3C);
    }
    libdunit::println("gui_shbuf_peer: shared capability round-trip OK");

    // The denial remains exact for the actual boot contract. Success or
    // any other errno is a failure, not a relaxed acceptable result.
    let installed=installed_dwm_marker();
    let expected=if installed{libdunit::EPERM}else{libdunit::EACCES};
    let block = [0u8; 4];
    let denied=libdunit::fb_present(&block, 1, 1, 0, 0)==expected;
    if denied {
        libdunit::println(if installed{"gui_shbuf_peer: framebuffer present denied OK (installed EPERM)"}
            else{"gui_shbuf_peer: framebuffer present denied OK (Live EACCES)"});
    } else {
        libdunit::println("gui_shbuf_peer: FAIL framebuffer present unexpected result");
    }

    libdunit::ipc_send(parent, b"done");
    libdunit::exit(if denied{0}else{4})
}
