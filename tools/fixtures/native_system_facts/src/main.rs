//! Actual native SDK SystemStats ABI readback (x86), or precise refusal without
//! partial wire (private ARM). The real monotonic service is independently usable.
#![no_std]
#![no_main]
use libdunit::{self as d, SystemStats};
use core::mem::{size_of, transmute};

const _: () = assert!(size_of::<SystemStats>() == 232);
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { d::exit(201) }
fn check(ok: bool, code: i32) { if !ok { d::exit(code); } }
fn clock(id: usize, p: usize) -> isize { d::syscall2(d::SYSCALL_CLOCK_GET_TIME,id,p) }
fn ns(pair: [u64;2]) -> Option<u64> {
    (pair[1]<1_000_000_000).then_some(())?;
    pair[0].checked_mul(1_000_000_000)?.checked_add(pair[1])
}
fn monotonic() -> u64 {
    let mut pair=[u64::MAX;2];
    check(clock(1,pair.as_mut_ptr() as usize)==0,202);
    ns(pair).unwrap_or_else(||d::exit(203))
}
fn untouched() -> SystemStats { unsafe { transmute([0xa5a5_a5a5_a5a5_a5a5u64;29]) } }
fn words(s: SystemStats) -> [u64;29] { unsafe { transmute(s) } }

#[cfg(target_arch="x86_64")]
fn valid(s: SystemStats) -> bool {
    s.process_total>0 && s.process_running>0
        && s.process_prepared+s.process_ready+s.process_running+s.process_blocked+s.process_dead+s.process_reaped==s.process_total
        && s.pmm_total_bytes>0 && s.pmm_used_bytes+s.pmm_free_bytes==s.pmm_total_bytes
        && s.heap_total_bytes>0 && s.heap_used_bytes+s.heap_free_bytes==s.heap_total_bytes
        && s.fs_files>0 && s.fs_directories>0 && s.ipc_max_queue_messages>0
        && s.net_supported_nics<=s.net_total_nics && s.net_mmio_ready_nics<=s.net_total_nics
        && s.net_mac_ready_nics<=s.net_total_nics
        && s.uptime_available==1 && s.uptime_hz>0
}
#[no_mangle]
extern "C" fn _start(_argc: usize, _argv: usize, _envp: usize) -> ! {
    let first=monotonic();
    check(first>0,204);
    let mut stats=untouched();
    #[cfg(target_arch="aarch64")]
    {
        let expected=words(stats);
        check(d::get_system_stats(&mut stats)==d::ENOSYS && words(stats)==expected,205);
        check(d::syscall1(d::SYSCALL_GET_SYSTEM_STATS,0)==d::ENOSYS,206);
        let mut sentinel=[0x1234,0xabcd];
        let saved=sentinel;
        check(clock(0,sentinel.as_mut_ptr() as usize)==d::EOPNOTSUPP && sentinel==saved,207);
        check(clock(2,sentinel.as_mut_ptr() as usize)==d::EINVAL && sentinel==saved,208);
        check(clock(1,0)==d::EFAULT,209);
        check(monotonic()>first,210);
        d::exit(58)
    }
    #[cfg(target_arch="x86_64")]
    {
        check(d::get_system_stats(&mut stats)==0 && valid(stats),211);
        check(words(stats).iter().all(|w|*w!=0xa5a5_a5a5_a5a5_a5a5),212);
        let after=monotonic();
        let hz=stats.uptime_hz as u128;
        let ticks=|t:u64|(t as u128*hz/1_000_000_000) as u64;
        check(ticks(first)<=stats.uptime_ticks && stats.uptime_ticks<=ticks(after),213);
        let fd=d::open("/assets/system-facts.bin",1);
        check(fd>=0,214);
        let mut opened=untouched();
        check(d::get_system_stats(&mut opened)==0 && valid(opened)
            && opened.fs_open_handles==stats.fs_open_handles+1,215);
        let mut contents=[0u8;4];
        check(d::read(fd as usize,&mut contents)==4 && &contents==b"real",216);
        check(d::close(fd as usize)==0,217);
        let mut closed=untouched();
        check(d::get_system_stats(&mut closed)==0 && valid(closed)
            && closed.fs_open_handles==stats.fs_open_handles,218);
        check(d::syscall1(d::SYSCALL_GET_SYSTEM_STATS,0)==d::EFAULT,219);
        let page=d::vm_map(0,4096,3,34);
        check(page>0,220);
        let edge=page as usize+4088;
        unsafe { (edge as *mut u64).write_volatile(0xaabb_ccdd_eeff_1122); }
        check(d::syscall1(d::SYSCALL_GET_SYSTEM_STATS,edge)==d::EFAULT
            && unsafe {(edge as *const u64).read_volatile()}==0xaabb_ccdd_eeff_1122,221);
        d::println("[NATIVE-SYSTEM-STATS] complete SDK wire, actual process/PMM/heap/root/IPC/NIC and clock; open/close delta and EFAULT PASS");
        d::exit(0)
    }
}
