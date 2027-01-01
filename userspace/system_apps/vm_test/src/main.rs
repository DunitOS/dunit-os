#![no_std]
#![no_main]

use core::panic::PanicInfo;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! { loop { core::hint::spin_loop(); } }

fn fail(reason: &str) -> ! {
    libdunit::print("vm_test: FAIL ");
    libdunit::println(reason);
    libdunit::exit(1)
}

fn wait_for(pid: u32, faulted: bool) {
    let mut status = libdunit::WaitStatus::empty();
    for _ in 0..50 {
        let result = libdunit::wait(pid, &mut status);
        if result == pid as isize {
            if (faulted && status.faulted()) || (!faulted && status.exited() && status.code == 0) {
                return;
            }
            fail("child status");
        }
        if result != libdunit::EAGAIN { fail("wait"); }
        libdunit::sleep_ms(10);
    }
    fail("wait timeout");
}

// A shared mapping that succeeds on its first page and collides on the
// second must retire only the newly installed borrowed prefix, never free
// the shared object or disturb the preexisting private mapping.
fn check_shared_partial_rollback(rw: usize, flags: usize) {
    const PAGE: usize = 4096;
    let base = libdunit::vm_map(0, 2 * PAGE, rw, flags);
    if base <= 0 { fail("shared rollback reservation"); }
    let base = base as usize;
    if libdunit::vm_unmap(base, 2 * PAGE) != 0
        || libdunit::vm_map(base + PAGE, PAGE, rw, flags) != (base + PAGE) as isize {
        fail("shared rollback blocker");
    }
    unsafe { ((base + PAGE) as *mut u8).write_volatile(0xa7); }
    let id = libdunit::shared_vm_create(2 * PAGE);
    if id <= 0 { fail("shared rollback create"); }
    let id = id as u64;
    if libdunit::shared_vm_map(id, base, rw) >= 0
        || libdunit::vm_map(base, PAGE, rw, flags) != base as isize {
        fail("shared rollback prefix");
    }
    unsafe { (base as *mut u8).write_volatile(0x5c); }
    let shared = libdunit::shared_vm_map(id, 0, rw);
    if shared <= 0 { fail("shared rollback backing"); }
    let shared = shared as usize;
    if unsafe { (shared as *const u8).read_volatile() != 0
        || ((shared + PAGE) as *const u8).read_volatile() != 0
        || (base as *const u8).read_volatile() != 0x5c
        || ((base + PAGE) as *const u8).read_volatile() != 0xa7 } {
        fail("shared rollback ownership");
    }
    let mut before = libdunit::SystemStats::default();
    let mut after = libdunit::SystemStats::default();
    if libdunit::get_system_stats(&mut before) != 0
        || libdunit::vm_unmap(shared, 2 * PAGE) != 0
        || libdunit::shared_vm_close(id) != 0
        || libdunit::get_system_stats(&mut after) != 0
        || after.pmm_free_bytes < before.pmm_free_bytes + (2 * PAGE) as u64
        || libdunit::vm_unmap(base, 2 * PAGE) != 0 {
        fail("shared rollback reclaim");
    }
    libdunit::println("vm_test: borrowed prefix rollback and backing reclaim OK");
}

// Reproduce a file loader leaving a reservation just above the mmap cursor.
// Both explicit placements must fail. Automatic placement must find a gap
// without replacing either the eager page or the lazy reservation.
fn check_shared_gap(rw: usize, flags: usize) {
    const PAGE: usize = 4096;
    const LAZY: usize = 512 * 1024;
    let base = libdunit::vm_map(0, PAGE, rw, flags);
    if base <= 0 { fail("shared gap base"); }
    let base = base as usize;
    let eager = base + PAGE;
    let lazy = eager + PAGE;
    if libdunit::vm_map(eager, PAGE, rw, flags) != eager as isize
        || libdunit::vm_map(lazy, LAZY, rw, flags) != lazy as isize {
        fail("shared gap reservations");
    }
    unsafe { (eager as *mut u8).write_volatile(0x54); }
    let handle = libdunit::handle_create_shared(2 * PAGE);
    if handle <= 0 { fail("shared gap create"); }
    let handle = handle as u32;
    if libdunit::handle_map(handle, eager, 2 * PAGE) >= 0
        || libdunit::handle_map(handle, lazy, 2 * PAGE) >= 0 {
        fail("shared explicit collision");
    }
    let address = libdunit::handle_map(handle, 0, 2 * PAGE);
    if address <= 0 { fail("shared automatic gap"); }
    let address = address as usize;
    if address < lazy + LAZY && address + 2 * PAGE > base {
        fail("shared automatic overlap");
    }
    unsafe {
        (address as *mut u8).write_volatile(0xc3);
        if (eager as *const u8).read_volatile() != 0x54
            || (lazy as *const u8).read_volatile() != 0 {
            fail("shared gap data");
        }
    }
    if libdunit::shared_buffer::release(handle, address, 2 * PAGE) != 0
        || libdunit::vm_unmap(base, 2 * PAGE + LAZY) != 0 {
        fail("shared gap release");
    }
    libdunit::println("vm_test: shared placement skips eager and lazy ranges OK");
}

fn check_mixed_coverage(rw: usize, flags: usize) {
    const PAGE: usize = 4096;
    const LAZY: usize = 2 * 1024 * 1024;
    const TOTAL: usize = LAZY + 2 * PAGE;
    let base = libdunit::vm_map(0, TOTAL, 0, flags);
    if base <= 0 { fail("mixed range reservation"); }
    let base = base as usize;
    let lazy = base + PAGE;
    let tail = lazy + LAZY;
    if libdunit::vm_unmap(base, TOTAL) != 0
        || libdunit::vm_map(base, PAGE, rw, flags) != base as isize
        || libdunit::vm_map(lazy, LAZY, rw, flags) != lazy as isize
        || libdunit::vm_map(tail, PAGE, rw, flags) != tail as isize {
        fail("mixed eager and lazy setup");
    }
    unsafe {
        (base as *mut u8).write_volatile(53);
        (tail as *mut u8).write_volatile(65);
    }
    if libdunit::vm_protect(base, TOTAL, libdunit::VM_PROT_READ) != 0
        || unsafe { (base as *const u8).read_volatile() != 53
            || (lazy as *const u8).read_volatile() != 0
            || (tail as *const u8).read_volatile() != 65 }
        || libdunit::vm_unmap(lazy, PAGE) != 0
        || libdunit::vm_unmap(base, TOTAL) != libdunit::EINVAL
        || libdunit::vm_protect(base, TOTAL, rw) != libdunit::EINVAL
        || libdunit::vm_unmap(base, PAGE) != 0
        || libdunit::vm_unmap(lazy + PAGE, LAZY) != 0 {
        fail("mixed range coverage or hole rejection");
    }
    libdunit::println("vm_test: mixed eager and lazy coverage OK");
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    libdunit::println("vm_test: start");
    let rw = libdunit::VM_PROT_READ | libdunit::VM_PROT_WRITE;
    let flags = libdunit::VM_MAP_PRIVATE | libdunit::VM_MAP_ANONYMOUS;
    let base = libdunit::vm_map(0, 8192, rw, flags);
    if base < 0 { fail("private mmap"); }
    let base = base as usize;
    unsafe {
        if (base as *const u8).read_volatile() != 0 { fail("zero fill"); }
        (base as *mut u8).write_volatile(11);
        ((base + 4096) as *mut u8).write_volatile(12);
    }
    if libdunit::vm_protect(base + 4096, 4096, libdunit::VM_PROT_READ) != 0 {
        fail("protect read");
    }
    if libdunit::vm_protect(base + 4096, 4096, 0) != 0 { fail("protect none"); }
    if libdunit::vm_protect(base + 4096, 4096, rw) != 0 { fail("protect restore"); }
    if unsafe { ((base + 4096) as *const u8).read_volatile() } != 12 { fail("protect data"); }
    if libdunit::vm_protect(base, 4096, rw | libdunit::VM_PROT_EXEC) != libdunit::EINVAL {
        fail("W+X accepted");
    }
    if libdunit::vm_unmap(base + 4096, 4096) != 0 { fail("partial unmap"); }
    if libdunit::vm_map(base + 4096, 4096, rw, flags) != (base + 4096) as isize {
        fail("hole reuse");
    }
    if libdunit::vm_unmap(base, 8192) != 0 { fail("full unmap"); }
    if libdunit::vm_unmap(base, 4096) != libdunit::EINVAL { fail("double unmap"); }
    let none = libdunit::vm_map(0, 4096, 0, flags);
    if none < 0 || libdunit::vm_protect(none as usize, 4096, rw) != 0 {
        fail("PROT_NONE restore");
    }
    unsafe { (none as *mut u8).write_volatile(5); }
    if libdunit::vm_unmap(none as usize, 4096) != 0 { fail("PROT_NONE unmap"); }

    let guarded = libdunit::vm_map(0, 4096, rw, flags | libdunit::VM_MAP_GUARD);
    if guarded < 0 { fail("guarded mmap"); }
    let guarded = guarded as usize;
    if libdunit::vm_protect(guarded - 4096, 4096, rw) != libdunit::EINVAL {
        fail("guard protect");
    }
    if libdunit::vm_unmap(guarded, 4096) != 0 { fail("guard teardown"); }
    if libdunit::vm_map(guarded - 4096, 3 * 4096, rw, flags) != (guarded - 4096) as isize {
        fail("guard hole reuse");
    }
    if libdunit::vm_unmap(guarded - 4096, 3 * 4096) != 0 { fail("guard hole unmap"); }

    let id = libdunit::shared_vm_create(4096);
    if id <= 0 { fail("shared create"); }
    let id = id as u64;
    let mapped = libdunit::shared_vm_map(id, 0, rw);
    if mapped < 0 { fail("shared map"); }
    let mapped = mapped as usize;
    unsafe { (mapped as *mut u8).write_volatile(7); }
    let peer = libdunit::spawn("vm_peer");
    if peer <= 0 { fail("peer spawn"); }
    let mut msg = [0u8; 12];
    msg[..4].copy_from_slice(&libdunit::get_pid().to_le_bytes());
    msg[4..].copy_from_slice(&id.to_le_bytes());
    if libdunit::ipc_send(peer as u32, &msg) != 12 { fail("peer send"); }
    let mut ack = [0u8; 8];
    if libdunit::ipc_recv_blocking(&mut ack, 0) != 4 || &ack[..4] != b"done" {
        fail("peer ack");
    }
    wait_for(peer as u32, false);
    if unsafe { (mapped as *const u8).read_volatile() } != 9 { fail("shared data"); }
    let mut before = libdunit::SystemStats::default();
    if libdunit::get_system_stats(&mut before) != 0 { fail("stats before"); }
    if libdunit::vm_unmap(mapped, 4096) != 0 { fail("shared unmap"); }
    if libdunit::shared_vm_close(id) != 0 { fail("shared close"); }
    let mut after = libdunit::SystemStats::default();
    if libdunit::get_system_stats(&mut after) != 0
        || after.pmm_free_bytes < before.pmm_free_bytes + 4096 { fail("shared frame leak"); }
    if libdunit::shared_vm_map(id, 0, rw) >= 0 { fail("stale shared id"); }

    let second_id = libdunit::shared_vm_create(8192);
    if second_id <= 0 { fail("second shared create"); }
    let second_id = second_id as u64;
    let second = libdunit::shared_vm_map(second_id, 0, rw);
    if second < 0 { fail("second shared map"); }
    let second = second as usize;
    unsafe { ((second + 4096) as *mut u8).write_volatile(23); }
    if libdunit::vm_unmap(second, 4096) != 0 { fail("shared partial unmap"); }
    if libdunit::shared_vm_close(second_id) != 0 { fail("shared close with mapping"); }
    if unsafe { ((second + 4096) as *const u8).read_volatile() } != 23 {
        fail("shared live after close");
    }
    if libdunit::get_system_stats(&mut before) != 0 { fail("second stats before"); }
    if libdunit::vm_unmap(second + 4096, 4096) != 0 { fail("second shared unmap"); }
    if libdunit::get_system_stats(&mut after) != 0
        || after.pmm_free_bytes < before.pmm_free_bytes + 8192 {
        fail("second shared frame leak");
    }

    check_shared_partial_rollback(rw, flags);
    check_shared_gap(rw, flags);

    const SHARED_BYTES: usize = 8 * 1024 * 1024;
    if libdunit::shared_vm_create(0) != libdunit::EINVAL
        || libdunit::handle_create_shared(64 * 1024 * 1024 + 1) != libdunit::EINVAL {
        fail("shared size bounds");
    }
    let large = libdunit::shared_vm_create(SHARED_BYTES);
    if large <= 0 || libdunit::get_system_stats(&mut before) != 0 {
        fail("large shared allocation");
    }
    if libdunit::shared_vm_map(large as u64, usize::MAX & !4095, rw) != libdunit::EINVAL {
        fail("invalid shared map rollback");
    }
    let dense = libdunit::shared_vm_map(large as u64, 0, rw);
    if dense <= 0 { fail("dense shared map"); }
    let dense = dense as usize;
    let tail = dense + SHARED_BYTES - 4096;
    unsafe {
        (dense as *mut u8).write_volatile(31);
        (tail as *mut u8).write_volatile(47);
    }
    if libdunit::vm_protect(dense, SHARED_BYTES, 0) != 0
        || libdunit::vm_protect(dense, SHARED_BYTES, libdunit::VM_PROT_READ) != 0
        || libdunit::vm_unmap(dense + 4096, SHARED_BYTES - 8192) != 0
        || libdunit::vm_protect(dense, SHARED_BYTES, rw) != libdunit::EINVAL {
        fail("dense range protection or unmap");
    }
    if unsafe { (dense as *const u8).read_volatile() != 31 || (tail as *const u8).read_volatile() != 47 }
        || libdunit::vm_unmap(dense, 4096) != 0
        || libdunit::vm_unmap(tail, 4096) != 0 {
        fail("dense range boundary mappings");
    }
    if libdunit::shared_vm_close(large as u64) != 0
        || libdunit::get_system_stats(&mut after) != 0
        || after.pmm_free_bytes < before.pmm_free_bytes + SHARED_BYTES as u64 {
        fail("large shared allocation reclaim");
    }
    libdunit::println("vm_test: large shared allocation and reclaim OK");
    libdunit::println("vm_test: dense protect and partial unmap OK");

    const PRIVATE_BYTES: usize = 4 * 1024 * 1024;
    let private = libdunit::vm_map(0, PRIVATE_BYTES, rw, flags);
    if private <= 0 { fail("dense private map"); }
    let private = private as usize;
    for offset in (0..PRIVATE_BYTES).step_by(4096) {
        unsafe { ((private + offset) as *mut u8).write_volatile(59); }
    }
    if libdunit::get_system_stats(&mut before) != 0
        || libdunit::vm_unmap(private, PRIVATE_BYTES) != 0
        || libdunit::get_system_stats(&mut after) != 0
        || after.pmm_free_bytes < before.pmm_free_bytes + PRIVATE_BYTES as u64 {
        fail("dense private frame reclaim");
    }
    libdunit::println("vm_test: dense private frames reclaimed OK");
    check_mixed_coverage(rw, flags);

    for args in [
        &["vm_guard_fault"][..],
        &["vm_guard_fault", "upper"][..],
        &["vm_guard_fault", "eager", "prot_none"][..],
    ] {
        let fault = libdunit::process::spawn_args("/app/vm_guard_fault", args);
        if fault <= 0 { fail("initial protection fault spawn"); }
        wait_for(fault as u32, true);
    }
    libdunit::println("vm_test: initial guard and eager PROT_NONE faults OK");
    let fault = libdunit::spawn("vm_protect_fault");
    if fault <= 0 { fail("protect fault spawn"); }
    wait_for(fault as u32, true);
    libdunit::println("vm_test: OK");
    libdunit::exit(0)
}
