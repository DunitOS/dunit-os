//! BSP Limine handoff, before allocator, IRQ and AP initialization.
use crate::{
    arch::{
        boot_options::{self, BootOptions, ModuleSelection},
        limine, uart,
    },
    memory::pmm::MemRegion,
    storage::boot_disk::BootGptIdentity,
};
use core::{
    ffi::CStr,
    fmt::Write,
    ptr,
    sync::atomic::{AtomicU32, Ordering},
};

const MEM_REGION_MAX: usize = 32;
const EMPTY: MemRegion = MemRegion {
    base: 0,
    length: 0,
    region_type: 0,
    _pad: 0,
};
// Kept as existing kernel-private linkage for PMM host fixtures and readers.
#[no_mangle]
static mut boot_mem_regions: [MemRegion; MEM_REGION_MAX] = [EMPTY; MEM_REGION_MAX];
#[no_mangle]
static mut boot_mem_region_count: u64 = 0;
static BOOT_OPTIONS: AtomicU32 = AtomicU32::new(0);
fn options() -> BootOptions {
    BootOptions::from_bits(BOOT_OPTIONS.load(Ordering::Acquire))
}
#[no_mangle]
pub extern "C" fn hal_installed_root_mode() -> i32 {
    i32::from(options().installed_root)
}
#[no_mangle]
pub extern "C" fn hal_network_irq_test_enabled() -> i32 {
    i32::from(options().network_irq_test)
}
#[no_mangle]
pub extern "C" fn hal_wifi_gen2_probe_enabled() -> i32 {
    i32::from(options().wifi_gen2_probe)
}
#[no_mangle]
pub extern "C" fn hal_wifi_gen2_scan_enabled() -> i32 {
    i32::from(options().wifi_gen2_scan)
}
#[no_mangle]
pub extern "C" fn hal_smp_dispatch_disabled() -> i32 {
    i32::from(options().smp_disabled)
}
#[no_mangle]
pub extern "C" fn hal_bsp_pit_irq_masked() -> i32 {
    i32::from(options().bsp_pit_irq_masked)
}

unsafe fn copy_memmap(write: &mut impl FnMut(&str)) {
    write("[BOOT] memmap START\r\n");
    if let Some(map) = limine::MEMMAP.response().filter(|m| !m.entries.is_null()) {
        let mut count = 0;
        // Bound before filtering null entries, matching the original handoff.
        for i in 0..map.count.min(MEM_REGION_MAX as u64) as usize {
            if let Some(entry) = map.entries.add(i).read().as_ref() {
                (ptr::addr_of_mut!(boot_mem_regions) as *mut MemRegion)
                    .add(count)
                    .write(MemRegion {
                        base: entry.base,
                        length: entry.length,
                        region_type: entry.entry_type as u32,
                        _pad: 0,
                    });
                count += 1;
            }
        }
        ptr::addr_of_mut!(boot_mem_region_count).write(count as u64);
        write("[BOOT] memmap OK\r\n");
    } else {
        write("[BOOT] memmap FAIL\r\n");
    }
}
unsafe fn module_path(module: &limine::File) -> &[u8] {
    if module.path.is_null() {
        &[]
    } else {
        CStr::from_ptr(module.path.cast()).to_bytes()
    }
}
unsafe fn select_modules() -> ModuleSelection<&'static limine::File> {
    let mut result = ModuleSelection::new();
    if let Some(list) = limine::modules().filter(|m| !m.entries.is_null()) {
        for i in 0..list.count as usize {
            if let Some(file) = list
                .entries
                .add(i)
                .read()
                .as_ref()
                .filter(|f| !f.address.is_null())
            {
                let role = boot_options::module_role(module_path(file));
                result.consider(file, role, || {
                    let magic = &crate::initrd::DUNIT_INITRD_MAGIC;
                    file.size >= magic.len() as u64
                        && core::slice::from_raw_parts(file.address, magic.len()) == magic
                });
            }
        }
    }
    result
}
fn payload(file: Option<&limine::File>) -> (*const u8, u64) {
    file.map_or((ptr::null(), 0), |f| (f.address, f.size))
}

/// SAFETY: the BSP machine entry owns the stack; IRQs are masked and FPU
/// state is normalized before any compiler-generated Rust instructions.
#[no_mangle]
pub unsafe extern "C" fn boot_main() -> ! {
    ptr::addr_of_mut!(boot_mem_region_count).write(0);
    uart::serial_init();
    // Early diagnostics are best effort and use only BSP-local state.
    let mut tx = uart::Transmitter::new();
    let mut write = |text: &str| { let _ = tx.write_str(text); };
    write("[BOOT] START\r\n");
    let hhdm = if let Some(h) = limine::HHDM.response() {
        write("[BOOT] hhdm OK\r\n");
        h.value
    } else {
        write("[BOOT] hhdm FAIL\r\n");
        0
    };
    copy_memmap(&mut write);
    match limine::FIRMWARE.response() {
        Some(f) if f.value == 0 => write("[BOOT] firmware=BIOS\r\n"),
        Some(_) => write("[BOOT] firmware=UEFI\r\n"),
        None => write("[BOOT] firmware=unknown\r\n"),
    }
    let file = limine::KERNEL_FILE.response().and_then(|r| r.file.as_ref());
    let identity = file.filter(|f| f.media_type == 0).map(|f| BootGptIdentity {
        disk_guid: f.gpt_disk_uuid.gpt_bytes(),
        partition_guid: f.gpt_part_uuid.gpt_bytes(),
    });
    let line = file.map_or(ptr::null(), |f| f.cmdline);
    let opts = BootOptions::parse(boot_options::bounded_cmdline(line));
    BOOT_OPTIONS.store(opts.bits(), Ordering::Release);
    let terminal = opts.terminal_mode(line);
    if terminal {
        write("[BOOT] terminal mode OK\r\n");
    }
    let framebuffer = limine::FRAMEBUFFER
        .response()
        .map_or(ptr::null(), |r| r.first());
    write(if framebuffer.is_null() {
        "[BOOT] framebuffer FAIL\r\n"
    } else {
        "[BOOT] framebuffer OK\r\n"
    });
    let modules = select_modules();
    if modules.archive.is_some() {
        write("[BOOT] initrd payload OK\r\n");
    } else if modules.named_archive.is_some() {
        write("[BOOT] initrd payload has no DUNITRD1 signature\r\n");
    } else {
        write("[BOOT] initrd payload unavailable\r\n");
    }
    write(if modules.installer.is_some() {
        "[BOOT] installer payload OK\r\n"
    } else {
        "[BOOT] installer payload unavailable\r\n"
    });
    write(if modules.bios.is_some() {
        "[BOOT] BIOS payload OK\r\n"
    } else {
        "[BOOT] BIOS payload unavailable\r\n"
    });
    let (installer, installer_len) = payload(modules.installer);
    let (bios, bios_len) = payload(modules.bios);
    let (initrd, initrd_len) = payload(modules.initrd());
    write("[BOOT] kernel handoff START\r\n");
    // The Rust handoff is diverging: no unreachable success/return fiction.
    crate::kernel_main(
        framebuffer,
        i32::from(terminal),
        hhdm,
        installer,
        installer_len,
        bios,
        bios_len,
        initrd,
        initrd_len,
        identity.as_ref().map_or(ptr::null(), |p| p),
    )
}
