//! Run the real drivers with a bounded frame pool and simulated port I/O.
#[allow(dead_code)]
#[path = "../kernel/src/drivers/virtio_split_ring.rs"]
mod virtio_split_ring;
#[allow(dead_code)]
#[path = "../kernel/src/drivers/virtio_pci_caps.rs"]
mod virtio_pci_caps;
#[path = "../kernel/src/drivers/virtio_modern_pci.rs"]
mod virtio_modern_pci;
#[allow(dead_code)]
#[path = "../kernel/src/arch/mod.rs"]
mod arch;
#[path = "../kernel/src/sync.rs"]
mod sync;
#[path = "../kernel/src/initrd_archive.rs"]
mod initrd_archive;
extern crate alloc;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, OnceLock};

const BLOCK_SIZE: usize = 512;
#[derive(Debug, PartialEq, Eq)]
enum DunitFsError {
    Io,
}
#[path = "../kernel/src/fs/dunitfs_io.rs"]
mod dunitfs_io;

static TEST_LOCK: Mutex<()> = Mutex::new(());
// Host HBA standard-header model, separate from the existing per-port DMA
// model. It asserts the real PCI mask writes cannot precede handoff/reset.
struct AhciHeader {
    physical: usize,
    base: usize,
    registers: [u32; 64],
    handoff_remaining: Option<usize>,
    reset_remaining: Option<usize>,
    reset_done: bool,
    reset_writes: usize,
    maps: usize,
    unmaps: usize,
}
impl AhciHeader {
    fn read(&mut self, offset: usize) -> u32 {
        if offset == 0x28 && self.registers[0x28 / 4] & 2 != 0 {
            match self.handoff_remaining {
                Some(0) => self.registers[0x28 / 4] &= !(1 | 16),
                Some(n) => self.handoff_remaining = Some(n - 1),
                None => (),
            }
        }
        if offset == 4 && self.registers[1] & 1 != 0 {
            match self.reset_remaining {
                Some(0) => { self.registers[1] &= !1; self.reset_done = true; }
                Some(n) => self.reset_remaining = Some(n - 1),
                None => (),
            }
        }
        self.registers[offset / 4]
    }
    fn write(&mut self, offset: usize, value: u32) {
        if offset == 0x28 {
            // BOS and BB are read-only; OOC is W1C; SOOE/OOS are R/W.
            let old = self.registers[offset / 4];
            self.registers[offset / 4] = (old & (1 | 16 | 8)) & !(value & 8) | (value & (2 | 4));
        } else {
            self.registers[offset / 4] = value;
            if offset == 4 && value & 1 != 0 { self.reset_writes += 1; }
        }
    }
}
struct AhciPort {
    base: usize,
    registers: [u32; 32],
    delay: Option<usize>,
    remaining: Option<usize>,
    task_error: bool,
    issued: usize,
    completed_bytes: Option<(usize, u32)>,
    stuck_pointer: bool,
    completion_status: u32,
}
impl AhciPort {
    // Independent wire-layout device model: PRDBC is written by the HBA,
    // derived from the descriptors actually supplied by the production driver.
    fn complete_slot(&mut self) {
        let clb = u64::from(self.registers[0]) | (u64::from(self.registers[1]) << 32);
        assert_ne!(clb, 0, "active AHCI slot must retain its command list");
        let header = pool() + clb as usize;
        let bytes = unsafe {
            let count = core::ptr::read_volatile((header + 2) as *const u16) as usize;
            let table = pool() + core::ptr::read_volatile((header + 8) as *const u64) as usize;
            assert!(count <= 16);
            let mut total = 0;
            for i in 0..count {
                let desc = table + 128 + i * 16;
                total += (core::ptr::read_volatile((desc + 12) as *const u32) & 0x3f_ffff) + 1;
            }
            self.completed_bytes.filter(|(command, _)| *command == self.issued).map_or(total, |(_, bytes)| bytes)
        };
        unsafe { core::ptr::write_volatile((header + 4) as *mut u32, bytes) };
        self.registers[0x38 / 4] &= !1;
        self.registers[0x10 / 4] |= self.completion_status;
    }
}
struct VirtioCompletion {
    used: usize,
    data: usize,
    len: usize,
    status: usize,
}
impl VirtioCompletion {
    unsafe fn publish(&self, status: u8) {
        core::ptr::write_bytes(self.data as *mut u8, 0x66, self.len);
        core::ptr::write_volatile(self.status as *mut u8, status);
        let idx = core::ptr::read_volatile((self.used + 2) as *const u16);
        let slot = self.used + 4 + usize::from(idx % 8) * 8;
        core::ptr::write_volatile(slot as *mut u32, 0);
        core::ptr::write_volatile((slot + 4) as *mut u32, (self.len + 1) as u32);
        core::ptr::write_volatile((self.used + 2) as *mut u16, idx.wrapping_add(1));
    }
}
// Independent device-local PCI_CFG port model: natural access widths,
// exact selector fields and common/device/notify region wire offsets.
#[derive(Default)]
struct ModernBlk {
    status: u8,
    feature_select: usize,
    driver_select: usize,
    accepted: [u32; 2],
    offered: [u32; 2],
    generation: u8,
    size: u16,
    enabled: bool,
    addresses: [u32; 6],
    writeback: u8,
    accesses: usize,
    irq: u8,
    last_write: Vec<u8>,
    notify_count: usize,
    reject_features: bool,
    ignore_selector: bool,
    fail_second_pointer: bool,
    fail_reset: bool,
    bad_length: bool,
    ignore_writeback: bool,
}
impl ModernBlk {
    fn read(&mut self, offset: u32, width: u8) -> u32 {
        self.accesses += 1;
        match (offset, width) {
            (0, 4) => self.feature_select as u32,
            (4, 4) => self.offered[self.feature_select],
            (8, 4) => self.driver_select as u32,
            (12, 4) => self.accepted[self.driver_select],
            (16 | 26, 2) => 0xffff,
            (18, 2) => 1,
            (20, 1) => u32::from(self.status),
            (21, 1) => u32::from(self.generation),
            (22 | 30, 2) => 0,
            (24, 2) => u32::from(self.size),
            (28, 2) => u32::from(self.enabled),
            (32..=52, 4) => self.addresses[(offset as usize - 32) / 4],
            (0x1000, 1) => { let result = self.irq; self.irq = 0; result.into() }
            (0x2000, 4) => 32768,
            (0x2004, 4) => 0,
            (0x2020, 1) => self.writeback.into(),
            _ => panic!("unexpected PCI_CFG device read {offset:#x}/{width}"),
        }
    }
    fn write(&mut self, offset: u32, width: u8, value: u32, command: u32) {
        self.accesses += 1;
        match (offset, width) {
            (0, 4) => self.feature_select = value as usize,
            (8, 4) => self.driver_select = value as usize,
            (12, 4) => self.accepted[self.driver_select] = value,
            (16 | 26, 2) => assert_eq!(value, 0xffff),
            (20, 1) => {
                if value == 0 {
                    assert_eq!(command & 4, 0, "reset must be independently master-off");
                    if self.fail_reset { return; }
                    self.status = 0; self.enabled = false; self.accepted = [0; 2];
                    // Device reset intentionally leaves stale address values;
                    // the driver must explicitly retire them before page reuse.
                } else {
                    if value & 4 != 0 { assert_eq!(command & 0x404, 0x404); assert!(self.enabled); }
                    self.status = (value as u8) & if self.reject_features { !8 } else { 0xff };
                }
            }
            (22, 2) => assert_eq!(value, 0),
            (28, 2) => { assert_eq!(command & 4, 0); assert!(self.addresses[0] != 0); self.enabled = value == 1; }
            (32..=52, 4) => {
                assert_eq!(command & 4, 0, "must not program queue while mastering");
                let slot = (offset as usize - 32) / 4;
                if slot == 2 && value != 0 && self.fail_second_pointer { self.fail_reset = true; return; }
                self.addresses[slot] = value;
            }
            (0x2020, 1) => { if !self.ignore_writeback { self.writeback = value as u8; } }
            (0x3000, 2) => { assert_eq!(value, 0); self.notify(command); }
            _ => panic!("unexpected PCI_CFG device write {offset:#x}/{width}"),
        }
    }
    fn notify(&mut self, command: u32) {
        assert_eq!(self.status, 15); assert_eq!(command & 0x404, 0x404); assert!(self.enabled);
        self.notify_count += 1;
        let address = |i: usize| pool() + (u64::from(self.addresses[i]) | (u64::from(self.addresses[i+1]) << 32)) as usize;
        let desc = address(0); let avail = address(2); let used = address(4);
        unsafe {
            let index = core::ptr::read_volatile((avail + 2) as *const u16);
            let head = core::ptr::read_volatile((avail + 4 + 2 * usize::from(index.wrapping_sub(1) % self.size)) as *const u16);
            assert_eq!(head, 0);
            let read_desc = |i: u16| {
                let at = desc + usize::from(i) * 16;
                (pool() + core::ptr::read_volatile(at as *const u64) as usize,
                 core::ptr::read_volatile((at + 8) as *const u32) as usize,
                 core::ptr::read_volatile((at + 12) as *const u16),
                 core::ptr::read_volatile((at + 14) as *const u16))
            };
            let (header, len, flags, mut next) = read_desc(head);
            assert_eq!((len, flags), (16, 1));
            let op = core::ptr::read_volatile(header as *const u32);
            let mut written = 0usize;
            loop {
                assert!(next < self.size);
                let (ptr, len, flags, n) = read_desc(next);
                if flags & 1 == 0 { assert_eq!((len, flags), (1, 2)); core::ptr::write_volatile(ptr as *mut u8, 0); written += 1; break; }
                assert!(len <= 4096);
                if op == 0 { assert_eq!(flags, 3); core::ptr::write_bytes(ptr as *mut u8, 0x66, len); written += len; }
                else { assert_eq!((op, flags), (1, 1)); self.last_write.extend_from_slice(core::slice::from_raw_parts(ptr as *const u8, len)); }
                next = n;
            }
            let previous = core::ptr::read_volatile((used + 2) as *const u16);
            let entry = used + 4 + usize::from(previous % self.size) * 8;
            core::ptr::write_volatile(entry as *mut u32, 0);
            core::ptr::write_volatile((entry + 4) as *mut u32, if self.bad_length { 1 } else { written as u32 });
            core::ptr::write_volatile((used + 2) as *mut u16, previous.wrapping_add(1));
            self.irq = 1;
        }
    }
}
#[derive(Default)]
struct Hardware {
    modern: Option<ModernBlk>,
    next: usize,
    allocated: BTreeSet<usize>,
    freed: Vec<usize>,
    status: u8,
    stuck_reset: bool,
    notifications: usize,
    publications: usize,
    selected: u32,
    config: BTreeMap<u32, u32>,
    masks: BTreeMap<u32, u32>,
    ahci: Option<AhciPort>,
    ahci_header: Option<AhciHeader>,
    pci_mask_writes: usize,
    pci_sticky_command: u16,
    pci_stuck_bar_restore: bool,
    virtio_features: u32,
    virtio_guest_features: u32,
    virtio_writeback: u8,
    virtio_writeback_writes: usize,
    virtio_ignore_writeback_write: bool,
    virtio_capacity: u64,
    virtio_queue_size: u16,
    virtio_completion: Option<VirtioCompletion>,
    virtio_completion_status: u8,
    virtio_clock_step_ms: u64,
    virtio_clock_ms: u64,
    virtio_completion_at_ms: Option<u64>,
}
static HARDWARE: Mutex<Hardware> = Mutex::new(Hardware {
    modern: None,
    next: 4096,
    allocated: BTreeSet::new(),
    freed: Vec::new(),
    status: 0,
    stuck_reset: false,
    notifications: 0,
    publications: 0,
    selected: 0,
    config: BTreeMap::new(),
    masks: BTreeMap::new(),
    ahci: None,
    ahci_header: None,
    pci_mask_writes: 0,
    pci_sticky_command: 0,
    pci_stuck_bar_restore: false,
    virtio_features: 0,
    virtio_guest_features: 0,
    virtio_writeback: 0,
    virtio_writeback_writes: 0,
    virtio_ignore_writeback_write: false,
    virtio_capacity: 1024,
    virtio_queue_size: 8,
    virtio_completion: None,
    virtio_completion_status: 0,
    virtio_clock_step_ms: 0,
    virtio_clock_ms: 0,
    virtio_completion_at_ms: None,
});
fn reset() {
    *HARDWARE.lock().unwrap() = Hardware {
        next: 4096,
        virtio_capacity: 1024,
        virtio_queue_size: 8,
        ..Hardware::default()
    };
}
fn pool() -> usize {
    static POOL: OnceLock<usize> = OnceLock::new();
    *POOL.get_or_init(|| unsafe {
        let ptr =
            std::alloc::alloc_zeroed(std::alloc::Layout::from_size_align(1 << 20, 4096).unwrap());
        assert!(!ptr.is_null());
        ptr as usize
    })
}
mod clock {
    pub fn is_high_resolution() -> bool {
        crate::HARDWARE.lock().unwrap().virtio_clock_step_ms != 0
    }

    #[derive(Clone, Copy)]
    pub struct Deadline(u64);
    impl Deadline {
        pub fn after_ms(ms: u64) -> Self {
            Self(crate::HARDWARE.lock().unwrap().virtio_clock_ms + ms)
        }

        pub fn expired(self) -> bool {
            let mut hw = crate::HARDWARE.lock().unwrap();
            hw.virtio_clock_ms += hw.virtio_clock_step_ms;
            if hw.virtio_completion_at_ms == Some(hw.virtio_clock_ms) {
                unsafe { hw.virtio_completion.as_ref().unwrap().publish(hw.virtio_completion_status) };
            }
            hw.virtio_clock_ms >= self.0
        }
    }
}
mod memory {
    pub mod pmm {
        #[derive(Clone, Copy)]
        pub struct PhysicalAddress(pub usize);
        impl PhysicalAddress {
            pub fn as_usize(self) -> usize {
                self.0
            }
            pub fn from_usize(value: usize) -> Self {
                Self(value)
            }
        }
        pub struct Pmm;
        pub fn get_pmm() -> Option<&'static Pmm> {
            Some(&Pmm)
        }
        impl Pmm {
            pub fn alloc_frame(&self) -> Option<PhysicalAddress> {
                self.alloc_contiguous(1)
            }
            pub fn alloc_contiguous(&self, pages: usize) -> Option<PhysicalAddress> {
                self.alloc_contiguous_below(pages, usize::MAX)
            }
            pub fn alloc_frame_below(&self, limit: usize) -> Option<PhysicalAddress> {
                self.alloc_contiguous_below(1, limit)
            }
            pub fn alloc_contiguous_below(&self, pages: usize, limit: usize) -> Option<PhysicalAddress> {
                let mut h = crate::HARDWARE.lock().unwrap();
                let first = h.next;
                if first + pages * 4096 > limit.min(1 << 20) {
                    return None;
                }
                for page in 0..pages {
                    assert!(h.allocated.insert(first + page * 4096));
                }
                h.next += pages * 4096;
                Some(PhysicalAddress(first))
            }
            pub fn free_frame(&self, page: PhysicalAddress) {
                let mut h = crate::HARDWARE.lock().unwrap();
                assert!(h.allocated.remove(&page.0), "double free");
                h.freed.push(page.0);
            }
        }
    }
    pub mod vmm {
        pub fn phys_to_virt(phys: usize) -> usize {
            crate::pool() + phys
        }
        pub fn map_mmio_region(physical: usize, length: usize) -> Option<usize> {
            let mut h = crate::HARDWARE.lock().unwrap();
            let header = h.ahci_header.as_mut()?;
            if header.physical != physical || length > 0x100 { return None; }
            header.maps += 1;
            Some(header.base)
        }
        pub fn unmap_mmio_region(base: usize, _: usize) -> bool {
            let mut h = crate::HARDWARE.lock().unwrap();
            if let Some(header) = h.ahci_header.as_mut().filter(|header| header.base == base) {
                header.unmaps += 1;
            }
            true
        }
    }
}
mod serial {
    pub fn write_dec(_: u64) {}
    pub fn write_hex(_: u64, _: usize) {}
    pub fn write_hex8(_: u8) {}
    pub fn write_hex16(_: u16) {}
}
fn serial_write(_: &str) {}
mod hal {
    const MODERN_CFG_DATA: u32 = 0x80000094;
    fn indirect(h: &mut crate::Hardware, width: u8, write: Option<u32>) -> Option<u32> {
        if h.selected != MODERN_CFG_DATA || h.modern.is_none() { return None; }
        assert_eq!(h.config[&0x80000088] as u8, 4);
        assert_eq!(h.config[&0x80000090], u32::from(width));
        let offset = h.config[&0x8000008c];
        let command = h.config[&0x80000004];
        let modern = h.modern.as_mut().unwrap();
        match write { Some(v) => { modern.write(offset, width, v, command); Some(0) }, None => Some(modern.read(offset, width)) }
    }
    pub unsafe fn mmio_read32(register: *const u32) -> u32 {
        let mut h = crate::HARDWARE.lock().unwrap();
        if let Some(header) = h.ahci_header.as_mut() {
            if let Some(offset) = (register as usize).checked_sub(header.base).filter(|off| *off < 0x100) {
                return header.read(offset);
            }
        }
        if let Some(port) = h.ahci.as_mut() {
            if let Some(offset) = (register as usize)
                .checked_sub(port.base)
                .filter(|off| *off < 128)
            {
                if offset == 0x38 && port.registers[0x38 / 4] & 1 != 0 {
                    match port.remaining {
                        Some(0) => port.complete_slot(),
                        Some(n) => port.remaining = Some(n - 1),
                        None => {}
                    }
                }
                if offset == 0x10 && port.task_error && port.issued > 0 {
                    port.registers[0x10 / 4] |= 1 << 30;
                }
                return port.registers[offset / 4];
            }
        }
        core::ptr::read_volatile(register)
    }
    pub unsafe fn mmio_write32(register: *mut u32, value: u32) {
        let mut h = crate::HARDWARE.lock().unwrap();
        if let Some(header) = h.ahci_header.as_mut() {
            if let Some(offset) = (register as usize).checked_sub(header.base).filter(|off| *off < 0x100) {
                header.write(offset, value);
                return;
            }
        }
        if let Some(port) = h.ahci.as_mut() {
            if let Some(offset) = (register as usize)
                .checked_sub(port.base)
                .filter(|off| *off < 128)
            {
                if matches!(offset, 0x10 | 0x30) {
                    port.registers[offset / 4] &= !value; // W1C status/error registers
                } else if !(port.stuck_pointer && offset < 16 && value == 0) {
                    port.registers[offset / 4] = value;
                    if offset == 0x38 && value & 1 != 0 {
                        port.remaining = port.delay;
                        port.issued += 1;
                    }
                }
                return;
            }
        }
        core::ptr::write_volatile(register, value);
    }
    pub unsafe fn hal_inb(port: u16) -> u8 {
        let mut h = crate::HARDWARE.lock().unwrap();
        if port == 0xcfc { if let Some(v) = indirect(&mut h, 1, None) { return v as u8; } }
        if port == 52 { h.virtio_writeback } else { h.status }
    }
    pub unsafe fn hal_inw(port: u16) -> u16 {
        let mut h = crate::HARDWARE.lock().unwrap();
        if port == 0xcfc { if let Some(v) = indirect(&mut h, 2, None) { return v as u16; } }
        h.virtio_queue_size
    }
    pub unsafe fn hal_inl(port: u16) -> u32 {
        let mut h = crate::HARDWARE.lock().unwrap();
        if port == 0xcfc {
            if let Some(v) = indirect(&mut h, 4, None) { return v; }
            let value = h.config.get(&h.selected).copied().unwrap_or(u32::MAX);
            if value == u32::MAX {
                h.masks.get(&h.selected).copied().unwrap_or(value)
            } else {
                value
            }
        } else {
            match port {
                0 => h.virtio_features,
                20 => h.virtio_capacity as u32,
                24 => (h.virtio_capacity >> 32) as u32,
                _ => 0,
            }
        }
    }
    pub unsafe fn hal_outb(port: u16, value: u8) {
        let mut h = crate::HARDWARE.lock().unwrap();
        if port == 0xcfc && h.modern.is_some() {
            if indirect(&mut h, 1, Some(u32::from(value))).is_some() { return; }
            assert_eq!(h.selected, 0x80000088);
            let old = h.config[&h.selected];
            let key = h.selected;
            h.config.insert(key, (old & !255) | u32::from(value));
            return;
        }
        if port == 52 {
            // Legacy VirtIO cache config (offset 32 from config base 20).
            assert_ne!(h.virtio_guest_features & (1 << 11), 0);
            assert_eq!(h.status & 4, 0, "write-back mode must be set before DRIVER_OK");
            h.virtio_writeback_writes += 1;
            if !h.virtio_ignore_writeback_write {
                h.virtio_writeback = value;
            }
        } else if value != 0 || !h.stuck_reset {
            // Legacy QEMU sets the cache from FLUSH/WCE on DRIVER_OK if the
            // guest did not negotiate CONFIG_WCE. Toggling FLUSH alone would
            // enable writeback even if the driver did not touch config.
            if value & 4 != 0 && h.status & 4 == 0 && h.virtio_guest_features & (1 << 11) == 0 {
                h.virtio_writeback = u8::from(h.virtio_guest_features & (1 << 9) != 0);
            }
            h.status = value;
        }
    }
    pub unsafe fn hal_outw(port: u16, value: u16) {
        let mut h = crate::HARDWARE.lock().unwrap();
        if port == 0xcfc {
            if indirect(&mut h, 2, Some(u32::from(value))).is_some() { return; }
            let key = h.selected;
            let current = h.config.get(&key).copied().unwrap_or(0);
            let sticky = u32::from(h.pci_sticky_command) & current;
            h.config
                .insert(key, (current & 0xffff0000) | u32::from(value) | sticky);
        } else if port == 16 {
            h.notifications += 1;
            if h.virtio_completion_at_ms.is_none() {
                if let Some(completion) = &h.virtio_completion {
                    completion.publish(h.virtio_completion_status);
                }
            }
        }
    }
    pub unsafe fn hal_outl(port: u16, value: u32) {
        let mut h = crate::HARDWARE.lock().unwrap();
        if port == 0xcf8 {
            h.selected = value;
        } else if port == 0xcfc {
            if indirect(&mut h, 4, Some(value)).is_some() { return; }
            let key = h.selected;
            if h.modern.as_ref().is_some_and(|m| m.ignore_selector) && key == 0x8000008c { return; }
            if key & 0xfc == 4 {
                let current = h.config.get(&key).copied().unwrap_or(0);
                h.config.insert(
                    key,
                    (current & !(value & 0xffff0000)) & 0xffff0000 | (value & 0xffff),
                );
            } else {
                if (0x10..=0x24).contains(&(key & 0xfc)) && value == u32::MAX {
                    h.pci_mask_writes += 1;
                    if let Some(header) = h.ahci_header.as_ref() {
                        assert!(header.reset_done);
                        assert_eq!(header.registers[0x28 / 4] & (1 | 16 | 2), 2);
                        assert_eq!(h.config.get(&0x80000004).copied().unwrap() & 7, 0);
                    }
                }
                if !(h.pci_stuck_bar_restore && value != u32::MAX && h.config.get(&key) == Some(&u32::MAX)) {
                    h.config.insert(key, value);
                }
            }
        } else if port == 4 {
            h.virtio_guest_features = value;
        }
        drop(h);
        std::thread::yield_now();
    }
}
mod drivers {
    pub mod block {
        include!("../kernel/src/drivers/block.rs");
    }
    pub mod registry {
        include!("../kernel/src/drivers/registry.rs");
    }
    pub mod pci {
        include!("../kernel/src/drivers/pci.rs");
        #[test]
        fn generic_scan_never_follows_a_known_pci_cfg_data_field() {
            let _test = crate::TEST_LOCK.lock().unwrap(); crate::reset();
            // Type 5 cap links directly to its own data. The port model would
            // panic if generic scan treated that indirect register as a header.
            { let mut h=crate::HARDWARE.lock().unwrap(); h.modern=Some(crate::ModernBlk::default());
              h.config.insert(0x80000004,0x00100106); h.config.insert(0x80000034,0x84);
              h.config.insert(0x80000084,0x05149409); }
            let caps=read_capabilities(0,0,0,true); assert_eq!(caps.count,1);
            let mut d=crate::pci_device(0);d.vendor_id=0x1af4;d.device_id=0x1041;d.capabilities.first_pointer=0x84;
            assert!(!message_interrupts_disabled(d));
            assert_eq!(crate::HARDWARE.lock().unwrap().modern.as_ref().unwrap().accesses,0);
        }
    }
}
mod fs {
    pub mod vfs {
        pub fn register_device_node(_: &str) {
            let mut blocks = [None; 8];
            crate::drivers::block::snapshot(&mut blocks);
            let mut devices = [None; 32];
            crate::drivers::registry::snapshot(&mut devices);
            crate::HARDWARE.lock().unwrap().publications += 1;
        }
    }
}
fn pci_device(device: u8) -> drivers::pci::PciDevice {
    drivers::pci::PciDevice {
        bus: 0,
        device,
        function: 0,
        vendor_id: 0,
        device_id: 0,
        class_code: 0,
        subclass: 0,
        prog_if: 0,
        header_type: 0,
        interrupt_line: 0,
        interrupt_pin: 0,
        capabilities: drivers::pci::PciCapabilities {
            first_pointer: 0,
            count: 0,
            has_msi: false,
            has_msix: false,
        },
    }
}
mod ahci {
    include!("../kernel/src/drivers/ahci.rs");
    fn disk(port: usize) -> AhciDisk {
        let dma = AhciDma {
            command_list: alloc_dma_page(true).unwrap(),
            received_fis: alloc_dma_page(true).unwrap(),
            command_table: alloc_dma_page(true).unwrap(),
            data: alloc_dma_pages(true).unwrap(),
        };
        write_address(port, PX_CLB, PX_CLBU, dma.command_list.phys);
        write_address(port, PX_FB, PX_FBU, dma.received_fis.phys);
        write32(port, PX_CMD, read32(port, PX_CMD) | PXCMD_ST | PXCMD_FRE);
        AhciDisk { port, failed: false, capacity_sectors: 1024, dma: Some(dma) }
    }
    fn modeled_port(delay: Option<usize>, task_error: bool) -> usize {
        let base = 0x10000;
        let mut registers = [0; 32];
        registers[PX_CMD / 4] = PXCMD_ST | PXCMD_FRE;
        crate::HARDWARE.lock().unwrap().ahci = Some(crate::AhciPort {
            base,
            registers,
            delay,
            remaining: None,
            task_error,
            issued: 0,
            completed_bytes: None,
            stuck_pointer: false,
            completion_status: 0,
        });
        base
    }
    fn backing(disk: &AhciDisk) -> Vec<u8> {
        let dma = disk.dma.as_ref().unwrap();
        let mut bytes = Vec::new();
        for page in [dma.command_list, dma.received_fis, dma.command_table]
            .iter()
            .chain(&dma.data)
        {
            bytes.extend_from_slice(unsafe {
                core::slice::from_raw_parts(page.virt as *const u8, PAGE_SIZE)
            });
        }
        bytes
    }
    fn disk_with_identify_data(
        port: usize,
        word106: u16,
        logical_words: u32,
        capacity: u64,
    ) -> AhciDisk {
        let mut disk = disk(port);
        disk.capacity_sectors = 0;
        let dma = disk.dma.as_ref().unwrap();
        let identify = unsafe {
            core::slice::from_raw_parts_mut(dma.data[0].virt as *mut u8, SECTOR_SIZE)
        };
        identify[2 * 83..2 * 84].copy_from_slice(&0x4400u16.to_le_bytes());
        identify[2 * 100..2 * 104].copy_from_slice(&capacity.to_le_bytes());
        identify[2 * 106..2 * 107].copy_from_slice(&word106.to_le_bytes());
        identify[2 * 117..2 * 119].copy_from_slice(&logical_words.to_le_bytes());
        disk
    }
    #[test]
    fn write_barrier_reuses_ahci_flush_on_write() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        let port = modeled_port(Some(0), false);
        DISKS.lock()[0] = Some(disk(port));
        AHCI_DISK_COUNT.store(1, Ordering::Relaxed);
        register_disks();
        assert_eq!(block::durability("sda"), Ok(block::BlockDurability::OnWrite));
        assert_eq!(block::write_block("sda", 8, &[0xaa; SECTOR_SIZE]), Ok(SECTOR_SIZE));
        assert_eq!(crate::HARDWARE.lock().unwrap().ahci.as_ref().unwrap().issued, 2);
        assert_eq!(block::write_barrier("sda"), Ok(()));
        assert_eq!(crate::HARDWARE.lock().unwrap().ahci.as_ref().unwrap().issued, 2);
        AHCI_DISK_COUNT.store(0, Ordering::Relaxed);
        retire_disk(DISKS.lock()[0].take().unwrap());
    }
    #[test]
    fn identify_accepts_512_byte_lbas_and_rejects_other_logical_sizes() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        let port = modeled_port(Some(0), false);
        let unsupported = Err(AhciError::UnsupportedSectorSize);
        for (word106, logical_words, expected) in [
            (0x0000, 0, Ok(())), // Legacy default.
            (0x4000, 2048, Ok(())), // No explicit logical size.
            (0x6003, 2048, Ok(())), // 512e with eight logical sectors per physical sector.
            (0xd000, 2048, Ok(())), // Invalid word 106 ignores words 117/118.
            (0x5000, 2048, unsupported), // 4Kn.
            (0x5000, 0, unsupported), // Malformed explicit length.
            (0x5000, 255, unsupported),
            (0x5000, 0x1_0100, unsupported), // The upper word of the declared size matters.
        ] {
            let mut disk = disk_with_identify_data(port, word106, logical_words, 1024);
            assert_eq!(
                identify(&mut disk),
                expected,
                "IDENTIFY word 106 = {word106:#06x}, words = {logical_words}"
            );
            assert_eq!(disk.capacity_sectors, if expected.is_ok() { 1024 } else { 0 });
            retire_disk(disk);
        }
        assert!(crate::HARDWARE.lock().unwrap().allocated.is_empty());
    }
    #[test]
    fn identify_rejects_capacity_that_would_wrap_a_dma_command_lba() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        let port = modeled_port(Some(0), false);

        let mut invalid = disk_with_identify_data(port, 0, 0, LBA48_SECTOR_LIMIT + 1);
        assert_eq!(identify(&mut invalid), Err(AhciError::CapacityExceedsLba48));
        assert_eq!(invalid.capacity_sectors, 0);
        retire_disk(invalid);

        let mut valid = disk_with_identify_data(port, 0, 0, LBA48_SECTOR_LIMIT);
        assert_eq!(identify(&mut valid), Ok(()));
        assert_eq!(valid.capacity_sectors, LBA48_SECTOR_LIMIT);
        let fis = valid.dma.as_ref().unwrap().command_table.virt + COMMAND_TABLE_CFIS;
        DISKS.lock()[0] = Some(valid);
        let mut read = [0; SECTOR_SIZE];
        assert_eq!(
            transfer_read(0, LBA48_SECTOR_LIMIT - 1, &mut read),
            Ok(SECTOR_SIZE)
        );
        for offset in [4, 5, 6, 8, 9, 10] {
            assert_eq!(
                unsafe { core::ptr::read_volatile((fis + offset) as *const u8) },
                0xff
            );
        }
        assert_eq!(
            transfer_read(0, LBA48_SECTOR_LIMIT, &mut read),
            Err(BlockError::OutOfRange)
        );
        retire_disk(DISKS.lock()[0].take().unwrap());
        let hardware = crate::HARDWARE.lock().unwrap();
        assert!(hardware.allocated.is_empty());
        assert_eq!(hardware.ahci.as_ref().unwrap().issued, 3);
    }
    #[test]
    fn delayed_command_completion_and_flush_finish_before_pages_retire() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        let port = modeled_port(Some(5), false);
        DISKS.lock()[0] = Some(disk(port));
        assert_eq!(transfer_write(0, 7, &[0x55; 512]), Ok(512));
        assert_eq!(
            crate::HARDWARE
                .lock()
                .unwrap()
                .ahci
                .as_ref()
                .unwrap()
                .issued,
            2
        );
        let disk = DISKS.lock()[0].take().unwrap();
        assert!(!disk.failed);
        assert_eq!(
            unsafe { core::slice::from_raw_parts(disk.dma.as_ref().unwrap().data[0].virt as *const u8, 512) },
            [0x55; 512]
        );
        assert!(crate::HARDWARE.lock().unwrap().freed.is_empty());
        retire_disk(disk);
        assert!(crate::HARDWARE.lock().unwrap().allocated.is_empty());
    }
    #[test]
    fn late_ci_completion_cannot_reenable_or_rewrite_a_timed_out_disk() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        let port = modeled_port(None, false);
        write32(port, PX_CMD, read32(port, PX_CMD) | PXCMD_CR);
        DISKS.lock()[0] = Some(disk(port));
        assert_eq!(transfer_write(0, 7, &[0x55; 512]), Err(BlockError::Io));
        assert_eq!(
            AHCI_LAST_ERROR.load(Ordering::Acquire),
            AhciError::CommandTimeout.code()
        );
        let before = backing(DISKS.lock()[0].as_ref().unwrap());
        crate::HARDWARE
            .lock()
            .unwrap()
            .ahci
            .as_mut()
            .unwrap()
            .remaining = Some(0);
        assert_eq!(read32(port, PX_CI), 0); // the device completes after the caller timed out
        let after_late_dma = backing(DISKS.lock()[0].as_ref().unwrap());
        let mut expected = before;
        expected[4..8].copy_from_slice(&512u32.to_le_bytes());
        assert_eq!(after_late_dma, expected); // only the HBA's PRDBC store was permitted
        assert_eq!(transfer_write(0, 8, &[0xaa; 512]), Err(BlockError::Io));
        let mut read = [0xcc; 512];
        assert_eq!(transfer_read(0, 7, &mut read), Err(BlockError::Io));
        assert_eq!(read, [0xcc; 512]);
        assert_eq!(backing(DISKS.lock()[0].as_ref().unwrap()), after_late_dma);
        let h = crate::HARDWARE.lock().unwrap();
        assert_eq!(h.ahci.as_ref().unwrap().issued, 1);
        assert!(h.freed.is_empty());
        drop(h);
        DISKS.lock()[0] = None;
    }
    #[test]
    fn task_file_error_with_active_ci_and_failed_stop_retains_backing() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        let port = modeled_port(None, true);
        crate::HARDWARE
            .lock()
            .unwrap()
            .ahci
            .as_mut()
            .unwrap()
            .registers[PX_CMD / 4] |= PXCMD_CR | PXCMD_FR;
        let mut disk = disk(port);
        assert_eq!(
            issue_data(&mut disk, ATA_CMD_READ_DMA_EXT, 0, None, 1),
            Err(AhciError::TaskFile)
        );
        assert!(disk.failed);
        assert_eq!(read32(port, PX_CI), 1);
        let before = backing(&disk);
        assert_eq!(
            issue_nodata(&mut disk, ATA_CMD_FLUSH_CACHE_EXT),
            Err(AhciError::CommandTimeout)
        );
        assert_eq!(backing(&disk), before);
        retire_disk(disk);
        let h = crate::HARDWARE.lock().unwrap();
        assert_eq!(h.ahci.as_ref().unwrap().issued, 1);
        assert_eq!(h.allocated.len(), DATA_PAGES + 3);
        assert!(h.freed.is_empty());
    }
    #[test]
    fn busy_timeout_takes_disk_offline_before_a_retry_can_write_dma() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        let mut registers = [0u32; 32];
        let port = registers.as_mut_ptr() as usize;
        write32(port, PX_TFD, TFD_BSY);
        write32(port, PX_CMD, PXCMD_CR);
        let mut disk = disk(port);
        assert_eq!(
            issue_data(&mut disk, ATA_CMD_WRITE_DMA_EXT, 0, Some(&[0x55; 512]), 1),
            Err(AhciError::DeviceBusy)
        );
        assert!(disk.failed);
        let table =
            unsafe { core::slice::from_raw_parts(disk.dma.as_ref().unwrap().command_table.virt as *const u8, PAGE_SIZE) }
                .to_vec();
        write32(port, PX_TFD, 0); // delayed completion cannot re-enable the disk
        DISKS.lock()[0] = Some(disk);
        assert_eq!(transfer_write(0, 0, &[0x55; 512]), Err(BlockError::Io));
        let disks = DISKS.lock();
        let disk = disks[0].as_ref().unwrap();
        assert_eq!(table, unsafe {
            core::slice::from_raw_parts(disk.dma.as_ref().unwrap().command_table.virt as *const u8, PAGE_SIZE)
        });
        assert!(crate::HARDWARE.lock().unwrap().freed.is_empty());
        drop(disks);
        DISKS.lock()[0] = None;
    }
    #[test]
    fn confirmed_stop_after_transfer_timeout_retires_dma_once() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        let port = modeled_port(None, false);
        let device = disk(port);
        let dma = device.dma.as_ref().unwrap();
        write_address(port, PX_CLB, PX_CLBU, dma.command_list.phys);
        write_address(port, PX_FB, PX_FBU, dma.received_fis.phys);
        DISKS.lock()[0] = Some(device);
        assert_eq!(transfer_write(0, 7, &[0x55; 512]), Err(BlockError::Io));
        assert_eq!(read32(port, PX_CMD) & (PXCMD_ST | PXCMD_CR | PXCMD_FRE | PXCMD_FR), 0);
        assert_eq!(read32(port, PX_CLB), 0);
        assert_eq!(read32(port, PX_FB), 0);
        assert!(DISKS.lock()[0].as_ref().unwrap().dma.is_none());
        assert_eq!(transfer_write(0, 8, &[0xaa; 512]), Err(BlockError::Io));
        retire_disk(DISKS.lock()[0].take().unwrap());
        let h = crate::HARDWARE.lock().unwrap();
        assert!(h.allocated.is_empty());
        assert_eq!(h.freed.len(), DATA_PAGES + 3);
        assert_eq!(h.ahci.as_ref().unwrap().issued, 1);
    }
    #[test]
    fn failed_stop_quarantines_all_dma_pages() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        for busy in [PXCMD_CR, PXCMD_FR, PXCMD_CR | PXCMD_FR] {
            let mut registers = [0u32; 32];
            registers[PX_CMD / 4] = PXCMD_ST | PXCMD_FRE | busy;
            retire_disk(disk(registers.as_mut_ptr() as usize));
            assert!(crate::HARDWARE.lock().unwrap().freed.is_empty());
        }
    }
    #[test]
    fn short_or_overlong_successful_completion_never_exposes_dma_data() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        for count in [0, 511, 513, u32::MAX] {
            crate::reset();
            let port = modeled_port(Some(0), false);
            crate::HARDWARE.lock().unwrap().ahci.as_mut().unwrap().completed_bytes = Some((1, count));
            DISKS.lock()[0] = Some(disk(port));
            let mut read = [0xcc; SECTOR_SIZE];
            assert_eq!(transfer_read(0, 3, &mut read), Err(BlockError::Io));
            assert_eq!(read, [0xcc; SECTOR_SIZE]);
            assert_eq!(AHCI_LAST_ERROR.load(Ordering::Acquire), AhciError::TransferLength.code());
            assert_eq!(transfer_write(0, 5, &[0x55; SECTOR_SIZE]), Err(BlockError::Io));
            retire_disk(DISKS.lock()[0].take().unwrap());
            let h = crate::HARDWARE.lock().unwrap();
            assert_eq!(h.ahci.as_ref().unwrap().issued, 1);
            assert_eq!(h.freed.len(), DATA_PAGES + 3);
        }
    }
    #[test]
    fn short_write_is_never_acknowledged_and_never_issues_flush() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        let port = modeled_port(Some(0), false);
        crate::HARDWARE.lock().unwrap().ahci.as_mut().unwrap().completed_bytes = Some((1, 512));
        DISKS.lock()[0] = Some(disk(port));
        assert_eq!(transfer_write(0, 7, &[0x55; 1024]), Err(BlockError::Io));
        assert_eq!(AHCI_LAST_ERROR.load(Ordering::Acquire), AhciError::TransferLength.code());
        assert_eq!(crate::HARDWARE.lock().unwrap().ahci.as_ref().unwrap().issued, 1);
        retire_disk(DISKS.lock()[0].take().unwrap());
    }
    #[test]
    fn erroneous_flush_and_host_bus_error_are_not_acknowledged() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        for (error_flags, count, issued, expected) in [(0, Some((2, 1)), 2, AhciError::TransferLength),
            (1 << 29, None, 1, AhciError::TaskFile)] {
            crate::reset();
            let port = modeled_port(Some(0), false);
            {
                let mut h = crate::HARDWARE.lock().unwrap();
                let p = h.ahci.as_mut().unwrap();
                p.completed_bytes = count;
                p.completion_status = error_flags;
            }
            DISKS.lock()[0] = Some(disk(port));
            assert_eq!(transfer_write(0, 7, &[0x55; 512]), Err(BlockError::Io));
            assert_eq!(AHCI_LAST_ERROR.load(Ordering::Acquire), expected.code());
            assert_eq!(crate::HARDWARE.lock().unwrap().ahci.as_ref().unwrap().issued, issued);
            retire_disk(DISKS.lock()[0].take().unwrap());
        }
    }
    #[test]
    fn stale_slot_and_ncq_activity_are_rejected_before_bounce_or_header_mutation() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        for offset in [PX_CI, PX_SACT] {
            crate::reset();
            let port = modeled_port(None, false);
            let dev = disk(port);
            let before = backing(&dev);
            {
                let mut h = crate::HARDWARE.lock().unwrap();
                let p = h.ahci.as_mut().unwrap();
                p.registers[offset / 4] = 2;
                p.registers[PX_CMD / 4] |= PXCMD_CR;
            }
            DISKS.lock()[0] = Some(dev);
            assert_eq!(transfer_write(0, 5, &[0xaa; 512]), Err(BlockError::Io));
            assert_eq!(AHCI_LAST_ERROR.load(Ordering::Acquire), AhciError::PortNotIdle.code());
            assert_eq!(backing(DISKS.lock()[0].as_ref().unwrap()), before);
            let h = crate::HARDWARE.lock().unwrap();
            assert_eq!(h.ahci.as_ref().unwrap().issued, 0);
            assert!(h.freed.is_empty());
            drop(h);
            DISKS.lock()[0] = None;
        }
    }
    #[test]
    fn stopped_port_with_uncleared_dma_address_quarantines_all_backing() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        let port = modeled_port(None, false);
        let mut dev = disk(port);
        crate::HARDWARE.lock().unwrap().ahci.as_mut().unwrap().stuck_pointer = true;
        let before = backing(&dev);
        retire_dma(&mut dev);
        assert!(port_stopped(port));
        assert_ne!(read32(port, PX_CLB), 0);
        assert_eq!(backing(&dev), before);
        assert!(crate::HARDWARE.lock().unwrap().freed.is_empty());
        crate::HARDWARE.lock().unwrap().ahci.as_mut().unwrap().stuck_pointer = false;
        retire_dma(&mut dev);
        retire_dma(&mut dev);
        assert!(dev.dma.is_none());
        assert_eq!(crate::HARDWARE.lock().unwrap().freed.len(), DATA_PAGES + 3);
    }
    #[test]
    fn actual_claim_waits_for_bios_and_reset_before_pci_probe() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        for (handoff, reset_delay, expected) in [(Some(3), Some(3), Ok(())),
            (None, Some(0), Err(AhciError::BiosHandoffTimeout)),
            (Some(0), None, Err(AhciError::ResetTimeout))] {
            crate::reset();
            {
                let mut h = crate::HARDWARE.lock().unwrap();
                h.config.insert(0x80000004, 0xa0000007);
                for slot in 0..5 { h.config.insert(0x80000010 + slot * 4, 0); }
                h.config.insert(0x80000024, 0xc0000000);
                h.masks.insert(0x80000024, 0xfffff000);
                let mut registers = [0; 64];
                registers[HBA_VS / 4] = 0x10301;
                registers[HBA_CAP2 / 4] = CAP2_BOH;
                registers[HBA_BOHC / 4] = BOHC_BOS | BOHC_BB | BOHC_OOC;
                h.ahci_header = Some(crate::AhciHeader { physical: 0xc0000000, base: 0x20000,
                    registers, handoff_remaining: handoff, reset_remaining: reset_delay,
                    reset_done: false, reset_writes: 0, maps: 0, unmaps: 0 });
            }
            let result = claim_controller(crate::pci_device(0));
            assert_eq!(result.as_ref().map(|_| ()).map_err(|e| *e), expected);
            if let Ok((claim, phys, cap, implemented)) = result {
                assert_eq!((phys, cap, implemented), (0xc0000000, 0, 0));
                assert_eq!(pci::command(crate::pci_device(0)), 0x403);
                drop(claim);
            }
            let h = crate::HARDWARE.lock().unwrap();
            let header = h.ahci_header.as_ref().unwrap();
            assert_eq!(header.registers[HBA_BOHC / 4] & BOHC_OOC, BOHC_OOC, "handoff preserves W1C notification");
            assert_eq!(header.maps, header.unmaps);
            assert_eq!(h.pci_mask_writes, usize::from(expected.is_ok()));
            assert_eq!(header.reset_writes, usize::from(handoff.is_some()));
            assert_eq!(h.config[&0x80000004], if handoff.is_none() { 0xa0000007 } else { 0xa0000400 });
            assert_eq!(h.config[&0x80000024], 0xc0000000);
        }
    }
    #[test]
    fn implemented_port_extent_is_bounded_by_capability() {
        assert_eq!(register_extent(0, 1), Ok(0x180));
        assert_eq!(register_extent(5, 0x3f), Ok(0x400));
        assert_eq!(register_extent(31, u32::MAX), Ok(0x1100));
        assert_eq!(register_extent(5, 1 << 31), Err(AhciError::InvalidController));
        assert_eq!(register_extent(u32::MAX, 0), Err(AhciError::InvalidController));
    }
    #[test]
    fn stopped_port_releases_each_page_once() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        let mut registers = [0u32; 32];
        retire_disk(disk(registers.as_mut_ptr() as usize));
        let h = crate::HARDWARE.lock().unwrap();
        assert_eq!(h.freed.len(), DATA_PAGES + 3);
        assert!(h.allocated.is_empty());
    }
}
mod virtio {
    include!("../kernel/src/drivers/virtio_blk.rs");
    // Independent wire-offset oracle for the device fixture.
    fn used_offset(base: usize, queue_size: usize) -> usize {
        base + ((queue_size * 16 + 4 + queue_size * 2 + 2 + 4095) & !4095)
    }
    fn modern_device() -> crate::drivers::pci::PciDevice {
        let mut d = crate::pci_device(0);
        d.vendor_id = 0x1af4; d.device_id = 0x1042; d.capabilities.first_pointer = 0x40;
        let mut h = crate::HARDWARE.lock().unwrap();
        h.modern = Some(crate::ModernBlk { offered: [VIRTIO_BLK_F_FLUSH | VIRTIO_BLK_F_CONFIG_WCE, 1], size: 8, writeback: 1, ..Default::default() });
        for (off, value) in [(0, 0x10421af4), (4, 0x00100106), (12, 0), (0x34, 0x40), (0x20, 0x10000004), (0x24, 0)] { h.config.insert(0x80000000 | off, value); }
        for off in [0x10,0x14,0x18,0x1c] { h.config.insert(0x80000000 | off, 0); }
        for (ptr, next, len, kind, start, extent) in [(0x40,0x50,16,1,0,0x1000), (0x50,0x64,20,2,0x3000,0x1000), (0x64,0x74,16,3,0x1000,0x1000), (0x74,0x84,16,4,0x2000,0x1000), (0x84,0,20,5,0,0)] {
            let base = 0x80000000 | ptr;
            h.config.insert(base, 9 | (next<<8) | (len<<16) | (kind<<24));
            h.config.insert(base+4, 4); h.config.insert(base+8,start); h.config.insert(base+12,extent);
        }
        h.config.insert(0x80000060, 4);
        d
    }
    #[test]
    fn modern_indirect_native_shape_and_exact_retirement() {
        let _test = crate::TEST_LOCK.lock().unwrap(); crate::reset();
        let dev = init_modern(modern_device()).unwrap(); assert!(dev.flush && !dev.readonly);
        *VD0.lock() = Some(dev);
        let mut data = [0u8; 8192]; assert_eq!(vd0_read(0, &mut data),Ok(8192)); assert_eq!(data,[0x66;8192]);
        assert_eq!(vd0_write(17,&[0x5a;512]),Ok(512)); assert_eq!(vd0_flush(),Ok(()));
        {
            let h = crate::HARDWARE.lock().unwrap(); let m = h.modern.as_ref().unwrap();
            assert_eq!(h.pci_mask_writes,0); assert_eq!(m.accepted,[VIRTIO_BLK_F_FLUSH | VIRTIO_BLK_F_CONFIG_WCE,1]);
            assert_eq!(m.notify_count,3); assert_eq!(m.writeback,0); assert_eq!(m.last_write,[0x5a;512]);
            assert_eq!(h.config[&0x80000004]&0xffff,0x506);
        }
        offline(VD0.lock().as_mut().unwrap());
        let h = crate::HARDWARE.lock().unwrap(); let m = h.modern.as_ref().unwrap();
        assert_eq!(m.addresses,[0;6]); assert!(!m.enabled); assert_eq!(m.status,0); assert!(h.allocated.is_empty());
        assert_eq!(h.config[&0x80000004]&0xffff,0x102);
        drop(h); *VD0.lock()=None;
    }
    #[test]
    fn modern_readonly_never_notifies_for_write_or_flush() {
        let _test = crate::TEST_LOCK.lock().unwrap(); crate::reset(); let d=modern_device();
        crate::HARDWARE.lock().unwrap().modern.as_mut().unwrap().offered[0] |= VIRTIO_BLK_F_RO;
        let dev=init_modern(d).unwrap(); assert!(dev.readonly && !dev.flush); *VD0.lock()=Some(dev);
        assert_eq!(vd0_write(0,&[0;512]),Err(BlockError::Io)); assert_eq!(vd0_flush(),Err(BlockError::Io));
        assert_eq!(vd0_read(0,&mut [0;512]),Ok(512)); assert_eq!(crate::HARDWARE.lock().unwrap().modern.as_ref().unwrap().notify_count,1);
        offline(VD0.lock().as_mut().unwrap()); *VD0.lock()=None;
    }
    #[test]
    fn modern_refuses_unconfirmed_selection_features_and_cache() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        for mode in 0..4 {
            crate::reset(); let d=modern_device();
            { let mut h=crate::HARDWARE.lock().unwrap(); let m=h.modern.as_mut().unwrap();
                match mode {0=>m.ignore_selector=true,1=>m.reject_features=true,2=>m.ignore_writeback=true,_=>m.offered[1]=0}; }
            assert!(init_modern(d).is_none()); let h=crate::HARDWARE.lock().unwrap();
            assert!(h.allocated.is_empty()); assert_eq!(h.pci_mask_writes,0); assert_eq!(h.config[&0x80000004]&4,0);
            if mode==0 { assert_eq!(h.modern.as_ref().unwrap().accesses,0); }
        }
    }
    #[test]
    fn modern_partial_publication_with_failed_reset_quarantines_all_pages() {
        let _test = crate::TEST_LOCK.lock().unwrap(); crate::reset(); let d=modern_device();
        crate::HARDWARE.lock().unwrap().modern.as_mut().unwrap().fail_second_pointer=true;
        assert!(init_modern(d).is_none()); let h=crate::HARDWARE.lock().unwrap();
        assert!(!h.allocated.is_empty()); assert!(h.freed.is_empty()); assert_ne!(h.modern.as_ref().unwrap().addresses[0],0);
        assert_eq!(h.config[&0x80000004]&4,0); assert_eq!(h.modern.as_ref().unwrap().notify_count,0);
    }
    #[test]
    fn modern_short_success_and_runtime_owner_loss_never_copy_or_retry() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        for mode in 0..3 {
            crate::reset(); let d=modern_device(); *VD0.lock()=Some(init_modern(d).unwrap());
            { let mut h=crate::HARDWARE.lock().unwrap(); match mode {0=>h.modern.as_mut().unwrap().bad_length=true,1=>{ let v=h.config[&0x80000004]; h.config.insert(0x80000004,v&!4); }, _=>h.modern.as_mut().unwrap().generation+=1} }
            let mut data=[0x55;512]; assert_eq!(vd0_read(0,&mut data),Err(BlockError::Io)); assert_eq!(data,[0x55;512]);
            assert_eq!(vd0_read(0,&mut data),Err(BlockError::Io)); let h=crate::HARDWARE.lock().unwrap();
            assert!(h.allocated.is_empty()); assert_eq!(h.modern.as_ref().unwrap().notify_count,usize::from(mode==0));
            assert_eq!(h.modern.as_ref().unwrap().addresses,[0;6]); drop(h); *VD0.lock()=None;
        }
    }
    #[test]
    fn modern_rejects_malformed_cap_and_msi_before_mutation() {
        let _test=crate::TEST_LOCK.lock().unwrap();
        for mode in 0..3 { crate::reset(); let d=modern_device();
            { let mut h=crate::HARDWARE.lock().unwrap(); match mode {0=>{h.config.insert(0x80000084,0x05040009);},1=>{h.config.insert(0x80000084,0x05149809); h.config.insert(0x80000098,0x00010005);},_=>{h.config.insert(0x8000007c,0x3000);} } }
            assert!(init_modern(d).is_none()); let h=crate::HARDWARE.lock().unwrap(); assert!(h.allocated.is_empty());
            assert_eq!(h.modern.as_ref().unwrap().accesses,0); assert_eq!(h.config[&0x80000004],0x00100106);
        }
    }
    fn device() -> VirtioBlkDevice {
        crate::HARDWARE.lock().unwrap().config.insert(0x80000010, 1);
        init_device(crate::pci_device(0)).unwrap()
    }
    #[test]
    fn readonly_feature_rejects_writes_before_dma_and_keeps_reads_working() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        {
            let mut h = crate::HARDWARE.lock().unwrap();
            h.config.insert(0x80000010, 1);
            h.virtio_features = VIRTIO_BLK_F_RO | VIRTIO_BLK_F_FLUSH | VIRTIO_BLK_F_CONFIG_WCE;
        }
        let dev = init_device(crate::pci_device(0)).unwrap();
        assert!(dev.readonly);
        assert!(!dev.flush);
        let dma = dev.dma.as_ref().unwrap();
        let meta = dma.meta_virt;
        let data_page = dma.data_pages[0].virt;
        let before = [meta, data_page].map(page_bytes);
        crate::HARDWARE.lock().unwrap().virtio_completion = Some(crate::VirtioCompletion {
            used: used_offset(dma.queue_virt, dma.layout.size()),
            data: data_page,
            len: 1024,
            status: meta + 64,
        });
        *VD0.lock() = Some(dev);
        assert_eq!(vd0_write(0, &[0xaa; 1024]), Err(BlockError::Io));
        assert_eq!(vd0_flush(), Err(BlockError::Io));
        assert_eq!(before, [meta, data_page].map(page_bytes));
        assert_eq!(crate::HARDWARE.lock().unwrap().notifications, 0);
        let mut data = [0; 1024];
        assert_eq!(vd0_read(0, &mut data), Ok(1024));
        assert_eq!(data, [0x66; 1024]);
        assert!(!VD0.lock().as_ref().unwrap().failed);
        let h = crate::HARDWARE.lock().unwrap();
        assert_eq!(h.virtio_guest_features, VIRTIO_BLK_F_RO);
        assert_eq!(h.virtio_writeback_writes, 0);
        assert_eq!(h.notifications, 1);
        drop(h);
        *VD0.lock() = None;
    }

    #[test]
    fn missing_cache_control_or_failed_readback_does_not_enable_flush() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        for (offered, ignore_mode_write, mode_writes) in [
            (VIRTIO_BLK_F_FLUSH, false, 0),
            (VIRTIO_BLK_F_CONFIG_WCE, false, 0),
            (VIRTIO_BLK_F_FLUSH | VIRTIO_BLK_F_CONFIG_WCE, true, 1),
        ] {
            crate::reset();
            {
                let mut h = crate::HARDWARE.lock().unwrap();
                h.virtio_features = offered;
                h.virtio_writeback = 1;
                h.virtio_ignore_writeback_write = ignore_mode_write;
            }
            let dev = device();
            assert!(!dev.flush);
            *VD0.lock() = Some(dev);
            assert_eq!(vd0_flush(), Err(BlockError::Io));
            let h = crate::HARDWARE.lock().unwrap();
            assert_eq!(h.virtio_guest_features, 0);
            assert_eq!(h.virtio_writeback, 0);
            assert_eq!(h.virtio_writeback_writes, mode_writes);
            assert_eq!(h.notifications, 0);
            drop(h);
            *VD0.lock() = None;
        }
    }

    #[test]
    fn flush_preserves_write_through_and_submits_only_header_and_status() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        let features = VIRTIO_BLK_F_FLUSH | VIRTIO_BLK_F_CONFIG_WCE;
        {
            let mut h = crate::HARDWARE.lock().unwrap();
            h.virtio_features = features;
            h.virtio_writeback = 1;
        }
        let dev = device();
        assert!(dev.flush);
        let dma = dev.dma.as_ref().unwrap();
        let queue = dma.queue_virt;
        let meta = dma.meta_virt;
        let meta_phys = dma.meta_phys;
        let data = dma.data_pages[0].virt;
        let before = page_bytes(data);
        {
            let mut h = crate::HARDWARE.lock().unwrap();
            assert_eq!(h.virtio_guest_features, features);
            assert_eq!(h.virtio_writeback, 0);
            assert_eq!(h.virtio_writeback_writes, 1);
            h.virtio_completion = Some(crate::VirtioCompletion {
                used: used_offset(queue, dma.layout.size()), data, len: 0, status: meta + 64,
            });
        }
        *VD0.lock() = Some(dev);
        assert_eq!(vd0_flush(), Ok(()));
        // Inspect the actual request and descriptor bytes written by the driver.
        let bytes = page_bytes(meta);
        assert_eq!(u32::from_le_bytes(bytes[..4].try_into().unwrap()), VIRTIO_BLK_T_FLUSH);
        assert_eq!(&bytes[4..16], &[0; 12]);
        let descriptors = page_bytes(queue);
        let desc = |slot: usize| {
            let bytes = &descriptors[slot * 16..(slot + 1) * 16];
            (
                u64::from_le_bytes(bytes[..8].try_into().unwrap()),
                u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
                u16::from_le_bytes(bytes[12..14].try_into().unwrap()),
                u16::from_le_bytes(bytes[14..16].try_into().unwrap()),
            )
        };
        assert_eq!(desc(0), (meta_phys as u64, 16, VRING_DESC_F_NEXT, 1));
        assert_eq!(desc(1), (meta_phys as u64 + 64, 1, VRING_DESC_F_WRITE, 0));
        assert_eq!(desc(2), (0, 0, 0, 0));
        assert_eq!(page_bytes(data), before);
        for status in [1, 2] {
            crate::HARDWARE.lock().unwrap().virtio_completion_status = status;
            assert_eq!(vd0_flush(), Err(BlockError::Io));
        }
        assert_eq!(crate::HARDWARE.lock().unwrap().notifications, 3);
        crate::HARDWARE.lock().unwrap().virtio_completion_status = 0;
        assert_eq!(vd0_write(1, &[0x55; SECTOR_SIZE]), Ok(SECTOR_SIZE));
        assert_eq!(crate::HARDWARE.lock().unwrap().notifications, 4, "no implicit flush");
        *VD0.lock() = None;
    }
    fn page_bytes(page: usize) -> Vec<u8> {
        unsafe { core::slice::from_raw_parts(page as *const u8, 4096) }.to_vec()
    }
    #[test]
    fn runtime_deadline_accepts_completion_beyond_boot_poll_budget() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        let dev = device();
        let dma = dev.dma.as_ref().unwrap();
        let delay = COMPLETION_TIMEOUT_MS / 2;
        {
            let mut hw = crate::HARDWARE.lock().unwrap();
            hw.virtio_clock_step_ms = delay;
            hw.virtio_completion_at_ms = Some(delay);
            hw.virtio_completion = Some(crate::VirtioCompletion {
                used: used_offset(dma.queue_virt, dma.layout.size()),
                data: dma.data_pages[0].virt,
                len: 512,
                status: dma.meta_virt + 64,
            });
        }
        *VD0.lock() = Some(dev);
        let mut data = [0; 512];
        assert_eq!(vd0_read(0, &mut data), Ok(512));
        assert_eq!(data, [0x66; 512]);
        assert!(!VD0.lock().as_ref().unwrap().failed);
        *VD0.lock() = None;
    }
    #[test]
    fn queue_allocation_failure_and_invalid_sizes_publish_failed_status() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        for size in [2, 3, 65535, 8] {
            crate::reset();
            {
                let mut h = crate::HARDWARE.lock().unwrap();
                h.config.insert(0x80000010, 1);
                h.virtio_queue_size = size;
                if size == 8 {
                    h.next = 1 << 20;
                }
            }
            assert!(init_device(crate::pci_device(0)).is_none());
            let h = crate::HARDWARE.lock().unwrap();
            assert_eq!(h.status, STATUS_ACKNOWLEDGE | STATUS_DRIVER | STATUS_FAILED);
            assert!(h.allocated.is_empty());
            assert_eq!(h.notifications, 0);
        }
    }
    #[test]
    fn completion_timeout_blocks_retry_even_when_reset_stays_stuck() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        let dev = device();
        let dma = dev.dma.as_ref().unwrap();
        let queue = dma.queue_virt;
        let pages = [dma.meta_virt, dma.data_pages[0].virt];
        {
            let mut h = crate::HARDWARE.lock().unwrap();
            h.status = STATUS_DRIVER_OK;
            h.stuck_reset = true;
        }
        *VD0.lock() = Some(dev);
        assert_eq!(vd0_write(0, &[0x55; 512]), Err(BlockError::Io));
        assert!(VD0.lock().as_ref().unwrap().failed);
        assert!(VD0.lock().as_ref().unwrap().dma.is_some());
        let data = pages.map(page_bytes);
        // A device can publish a late used entry after the caller has timed out.
        unsafe {
            write_u16(used_offset(queue, 8) + 2, 1);
        }
        assert_eq!(vd0_write(1, &[0xaa; 512]), Err(BlockError::Io));
        assert_eq!(data, pages.map(page_bytes));
        let h = crate::HARDWARE.lock().unwrap();
        assert_eq!(h.notifications, 1);
        assert!(h.freed.is_empty());
        drop(h);
        *VD0.lock() = None;
    }
    #[test]
    fn confirmed_reset_retires_every_dma_page_once() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        *VD0.lock() = Some(device());
        crate::HARDWARE.lock().unwrap().virtio_clock_step_ms = COMPLETION_TIMEOUT_MS / 2;
        let allocated = crate::HARDWARE.lock().unwrap().allocated.len();
        assert!(allocated > 0);
        assert_eq!(vd0_read(0, &mut [0; 512]), Err(BlockError::Io));
        assert!(VD0.lock().as_ref().unwrap().dma.is_none());
        assert_eq!(vd0_write(1, &[0xaa; 512]), Err(BlockError::Io));
        let h = crate::HARDWARE.lock().unwrap();
        assert!(h.allocated.is_empty());
        assert_eq!(h.freed.len(), allocated);
        assert_eq!(h.notifications, 1);
        assert_eq!(h.status, 0);
        assert_eq!(h.virtio_clock_ms, COMPLETION_TIMEOUT_MS);
        drop(h);
        *VD0.lock() = None;
    }
    #[test]
    fn reset_timeout_is_an_error_instead_of_reinitializing_a_live_device() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        {
            let mut h = crate::HARDWARE.lock().unwrap();
            h.status = STATUS_DRIVER_OK;
            h.stuck_reset = true;
        }
        let pci = crate::pci_device(0);
        crate::HARDWARE.lock().unwrap().config.insert(0x80000010, 1);
        assert!(init_device(pci).is_none());
        assert_eq!(crate::HARDWARE.lock().unwrap().status, STATUS_DRIVER_OK);
        assert!(crate::HARDWARE.lock().unwrap().allocated.is_empty());
    }
    #[test]
    fn queue_at_zero_is_returned_without_leaking_or_using_the_disabled_pfn() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        crate::HARDWARE.lock().unwrap().next = 0;
        let (phys, _) = alloc_contiguous_queue(8192).unwrap();
        assert_eq!(phys, 8192);
        let h = crate::HARDWARE.lock().unwrap();
        assert_eq!(h.freed, [0, 4096]);
        assert_eq!(h.allocated.len(), 2);
    }
    #[test]
    fn invalid_used_id_cannot_release_an_unrelated_chain() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        let dev = device();
        let dma = dev.dma.as_ref().unwrap();
        unsafe {
            write_u16(used_offset(dma.queue_virt, 8) + 2, 1);
            write_u32(used_offset(dma.queue_virt, 8) + 4, 7);
        }
        *VD0.lock() = Some(dev);
        assert_eq!(vd0_read(0, &mut [0; 512]), Err(BlockError::Io));
        assert!(VD0.lock().as_ref().unwrap().failed);
        *VD0.lock() = None;
    }
    #[test]
    fn invalid_full_range_never_submits_a_partial_write_or_read() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        crate::reset();
        *VD0.lock() = Some(device());
        for lba in [1023, 1024, u64::MAX] {
            assert_eq!(vd0_write(lba, &[0x55; 1024]), Err(BlockError::OutOfRange));
            let mut data = [0xaa; 1024];
            assert_eq!(vd0_read(lba, &mut data), Err(BlockError::OutOfRange));
            assert_eq!(data, [0xaa; 1024]);
        }
        assert_eq!(crate::HARDWARE.lock().unwrap().notifications, 0);
        assert!(!VD0.lock().as_ref().unwrap().failed);
        *VD0.lock() = None;
    }
}
#[test]
fn readonly_block_registration_never_dispatches_a_write_callback() {
    let _test = TEST_LOCK.lock().unwrap();
    reset();
    use drivers::block::{BlockDeviceInfo, BlockError};
    fn read(_: u64, data: &mut [u8]) -> Result<usize, BlockError> {
        data.fill(0x77);
        Ok(data.len())
    }
    fn write(_: u64, _: &[u8]) -> Result<usize, BlockError> {
        panic!("readonly write dispatched")
    }
    drivers::block::register_device(
        BlockDeviceInfo {
            name: "readonly",
            driver: "fixture",
            block_size: 512,
            blocks: 10,
            readonly: true,
        },
        read,
        write,
    );
    assert_eq!(
        drivers::block::write_block("readonly", 0, &[0x55; 512]),
        Err(BlockError::Io)
    );
    let mut data = [0; 512];
    assert_eq!(
        drivers::block::read_block("readonly", 0, &mut data),
        Ok(512)
    );
    assert_eq!(data, [0x77; 512]);
}
#[test]
fn block_callbacks_and_publication_can_reenter_the_registry() {
    let _test = TEST_LOCK.lock().unwrap();
    reset();
    fn read(_: u64, buf: &mut [u8]) -> Result<usize, drivers::block::BlockError> {
        let mut snapshot = [None; 8];
        drivers::block::snapshot(&mut snapshot);
        buf.fill(0x55);
        Ok(buf.len())
    }
    fn write(_: u64, buf: &[u8]) -> Result<usize, drivers::block::BlockError> {
        Ok(buf.len())
    }
    let info = drivers::block::BlockDeviceInfo {
        name: "test",
        driver: "test",
        block_size: 512,
        blocks: 100,
        readonly: false,
    };
    drivers::block::register_device(info, read, write);
    drivers::block::register_device(info, read, write);
    let mut data = [0; 512];
    assert_eq!(drivers::block::read_block("test", 0, &mut data), Ok(512));
    assert!(data.iter().all(|byte| *byte == 0x55));
    assert_eq!(HARDWARE.lock().unwrap().publications, 2);
}

#[test]
fn block_barrier_reports_unknown_and_readonly_and_dispatches_outside_registry_lock() {
    use drivers::block::{self, BarrierError, BlockDeviceInfo, BlockDurability, BlockError, WriteBarrier};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let _test = TEST_LOCK.lock().unwrap();
    reset();
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    fn read(_: u64, buf: &mut [u8]) -> Result<usize, BlockError> { Ok(buf.len()) }
    fn write(_: u64, buf: &[u8]) -> Result<usize, BlockError> { Ok(buf.len()) }
    fn flush() -> Result<(), BlockError> {
        // Would deadlock if dispatch held BLOCK_TABLE across the callback.
        let mut devices = [None; 8];
        assert!(block::snapshot(&mut devices) > 0);
        if CALLS.fetch_add(1, Ordering::Relaxed) == 0 { Ok(()) } else { Err(BlockError::Io) }
    }
    let info = BlockDeviceInfo {
        name: "barrier-test", driver: "fixture", block_size: 512, blocks: 1, readonly: false,
    };
    assert_eq!(block::durability("barrier-absent"), Err(BlockError::NotFound));
    assert_eq!(block::write_barrier("barrier-absent"), Err(BarrierError::Device(BlockError::NotFound)));
    block::register_device(info, read, write);
    assert_eq!(block::durability(info.name), Ok(BlockDurability::Unknown));
    assert_eq!(block::write_barrier(info.name), Err(BarrierError::Unsupported));
    assert_eq!(block::write_block(info.name, 0, &[0; 512]), Ok(512));

    block::register_device_with_write_barrier(
        BlockDeviceInfo { readonly: true, ..info }, read, write, WriteBarrier::Explicit(flush),
    );
    assert_eq!(block::durability(info.name), Ok(BlockDurability::Unknown));
    assert_eq!(block::write_barrier(info.name), Err(BarrierError::ReadOnly));
    block::register_device_with_write_barrier(info, read, write, WriteBarrier::Explicit(flush));
    assert_eq!(block::durability(info.name), Ok(BlockDurability::Explicit));
    assert_eq!(block::write_block(info.name, 0, &[0; 512]), Ok(512));
    assert_eq!(CALLS.load(Ordering::Relaxed), 0);
    assert_eq!(block::write_barrier(info.name), Ok(()));
    assert_eq!(block::write_barrier(info.name), Err(BarrierError::Device(BlockError::Io)));
    assert_eq!(CALLS.load(Ordering::Relaxed), 2);
}

mod readahead {
    use super::*;
    use crate::drivers::block::{self, BlockDeviceInfo, BlockError};
    use crate::dunitfs_io::ReadAheadCache;

    const DEVICE: BlockDeviceInfo = BlockDeviceInfo {
        name: "dunitfs-read-test", driver: "fixture", block_size: BLOCK_SIZE,
        blocks: 1024, readonly: false,
    };
    const START: u64 = 8;
    const BLOCKS: u64 = 1000;
    const FIRST: u64 = 32;
    const SECOND: u64 = 256;
    const THIRD: u64 = 512;

    struct Disk {
        reads: Vec<(u64, usize)>,
        modified: Option<(u64, u8, usize)>,
        short_read: Option<u64>,
        short_write: Option<usize>,
    }
    static DISK: Mutex<Disk> = Mutex::new(Disk {
        reads: Vec::new(), modified: None, short_read: None, short_write: None,
    });

    fn read(lba: u64, buffer: &mut [u8]) -> Result<usize, BlockError> {
        let mut disk = DISK.lock().unwrap();
        disk.reads.push((lba - START, buffer.len()));
        for (index, sector) in buffer.chunks_exact_mut(BLOCK_SIZE).enumerate() {
            let block = lba + index as u64;
            sector.fill(block as u8);
            if let Some((modified, byte, len)) = disk.modified {
                if modified == block {
                    sector[..len].fill(byte);
                }
            }
        }
        Ok(if disk.short_read == Some(lba) { buffer.len() - BLOCK_SIZE } else { buffer.len() })
    }

    fn write(lba: u64, buffer: &[u8]) -> Result<usize, BlockError> {
        assert_eq!(buffer.len(), BLOCK_SIZE);
        let mut disk = DISK.lock().unwrap();
        let len = disk.short_write.take().unwrap_or(buffer.len());
        disk.modified = Some((lba, buffer[0], len));
        Ok(len)
    }

    fn fixture() -> ReadAheadCache {
        *DISK.lock().unwrap() = Disk {
            reads: Vec::new(), modified: None, short_read: None, short_write: None,
        };
        block::register_device(DEVICE, read, write);
        ReadAheadCache::new()
    }

    fn byte(cache: &mut ReadAheadCache, physical: u64) -> Result<u8, DunitFsError> {
        let mut data = [0; 1];
        assert_eq!(cache.read_from_run(DEVICE, START, BLOCKS, physical, 64, 17, &mut data)?, 1);
        Ok(data[0])
    }

    #[test]
    fn alternating_streams_keep_disjoint_reads_after_a_write() {
        let _test = TEST_LOCK.lock().unwrap();
        let mut cache = fixture();
        for offset in 0..32 {
            for start in [FIRST, SECOND] {
                assert_eq!(byte(&mut cache, start + offset), Ok((START + start + offset) as u8));
            }
        }
        cache.invalidate(0, 8); // metadata writes leave both data windows eligible
        assert!(byte(&mut cache, FIRST + 1).is_ok());
        assert!(byte(&mut cache, SECOND + 1).is_ok());
        assert_eq!(DISK.lock().unwrap().reads.as_slice(), &[(FIRST, 32768), (SECOND, 32768)]);

        cache.invalidate(FIRST + 1, 1);
        dunitfs_io::write_partition_blocks(DEVICE, START, BLOCKS, FIRST + 1, &[0xed; BLOCK_SIZE]).unwrap();
        assert_eq!(byte(&mut cache, FIRST + 1), Ok(0xed));
        assert_eq!(byte(&mut cache, SECOND + 1), Ok((START + SECOND + 1) as u8));
        assert_eq!(DISK.lock().unwrap().reads.as_slice(),
                   &[(FIRST, 32768), (SECOND, 32768), (FIRST + 1, BLOCK_SIZE)]);
    }

    #[test]
    fn mixed_reads_and_overwrites_reload_only_the_changed_sector() {
        let _test = TEST_LOCK.lock().unwrap();
        let mut cache = fixture();
        assert_eq!(byte(&mut cache, FIRST), Ok((START + FIRST) as u8));
        assert_eq!(byte(&mut cache, SECOND), Ok((START + SECOND) as u8));
        let target = FIRST + 12;
        let mut checksum = 0u32;
        for trial in 0..32u8 {
            let modified = 0x80 + trial;
            cache.invalidate(target, 1);
            dunitfs_io::write_partition_blocks(DEVICE, START, BLOCKS, target, &[modified; BLOCK_SIZE]).unwrap();
            for (sector, expected) in [(FIRST + 10, 50), (target, modified), (FIRST + 30, 70), (SECOND + 1, 9)] {
                let observed = byte(&mut cache, sector).unwrap();
                assert_eq!(observed, expected);
                checksum += u32::from(observed);
            }
        }
        assert_eq!(checksum, 8720);
        let reads = &DISK.lock().unwrap().reads;
        let workload = &reads[2..];
        println!("{} callback reads, {} bytes, exact payload checksum {checksum}", workload.len(), workload.iter().map(|(_, size)| size).sum::<usize>());
        assert_eq!(workload, vec![(target, BLOCK_SIZE); 32]);
    }

    #[test]
    fn short_write_and_short_repair_never_publish_changed_or_partial_sectors() {
        let _test = TEST_LOCK.lock().unwrap();
        let mut cache = fixture();
        let changed = FIRST + 1;
        let old = (START + changed) as u8;
        assert_eq!(byte(&mut cache, FIRST), Ok((START + FIRST) as u8));
        assert_eq!(byte(&mut cache, SECOND), Ok((START + SECOND) as u8));
        cache.invalidate(changed, 1);
        DISK.lock().unwrap().short_write = Some(19);
        let write = dunitfs_io::write_partition_blocks(DEVICE, START, BLOCKS, changed, &[0xd0; BLOCK_SIZE]);
        assert_eq!(write, Err(DunitFsError::Io));

        let mut across = [0x62; 40];
        assert_eq!(cache.read_from_run(DEVICE, START, BLOCKS, FIRST, 64, BLOCK_SIZE - 17, &mut across), Ok(17));
        assert_eq!(&across[..17], &[(START + FIRST) as u8; 17]);
        assert_eq!(&across[17..], &[0x62; 23]);
        DISK.lock().unwrap().short_read = Some(START + changed);
        for _ in 0..2 {
            assert_eq!(byte(&mut cache, changed), Err(DunitFsError::Io));
        }
        assert_eq!(byte(&mut cache, changed + 1), Ok(old + 1));
        assert_eq!(byte(&mut cache, SECOND + 1), Ok((START + SECOND + 1) as u8));
        DISK.lock().unwrap().short_read = None;

        let mut actual = [0; 31];
        assert_eq!(cache.read_from_run(DEVICE, START, BLOCKS, changed, 63, 0, &mut actual), Ok(actual.len()));
        assert_eq!(&actual[..19], &[0xd0; 19]);
        assert_eq!(&actual[19..], &[old; 12]);
        assert_eq!(byte(&mut cache, changed), Ok(0xd0));
        assert_eq!(DISK.lock().unwrap().reads.as_slice(),
                   &[(FIRST, 32768), (SECOND, 32768), (changed, BLOCK_SIZE),
                     (changed, BLOCK_SIZE), (changed, BLOCK_SIZE)]);
    }

    #[test]
    fn repair_is_limited_to_the_current_extent_at_window_end() {
        let _test = TEST_LOCK.lock().unwrap();
        let mut cache = fixture();
        assert!(byte(&mut cache, FIRST).is_ok());
        assert!(byte(&mut cache, SECOND).is_ok());
        cache.invalidate(FIRST + 61, 9); // reaches past this window's final bit
        let mut out = [0x57; 2 * BLOCK_SIZE];
        assert_eq!(cache.read_from_run(DEVICE, START, BLOCKS, FIRST + 61, 1, 0, &mut out), Ok(BLOCK_SIZE));
        assert_eq!(&out[..BLOCK_SIZE], &[(START + FIRST + 61) as u8; BLOCK_SIZE]);
        assert_eq!(&out[BLOCK_SIZE..], &[0x57; BLOCK_SIZE]);
        assert_eq!(byte(&mut cache, FIRST + 62), Ok((START + FIRST + 62) as u8));
        assert_eq!(byte(&mut cache, FIRST + 63), Ok((START + FIRST + 63) as u8));
        assert_eq!(byte(&mut cache, FIRST + 60), Ok((START + FIRST + 60) as u8));
        assert_eq!(byte(&mut cache, SECOND + 1), Ok((START + SECOND + 1) as u8));
        assert_eq!(DISK.lock().unwrap().reads.as_slice(),
                   &[(FIRST, 32768), (SECOND, 32768), (FIRST + 61, BLOCK_SIZE),
                     (FIRST + 62, 2 * BLOCK_SIZE)]);
    }

    #[test]
    fn aligned_bulk_read_still_bypasses_the_window_on_a_miss() {
        let _test = TEST_LOCK.lock().unwrap();
        let mut cache = fixture();
        assert!(byte(&mut cache, FIRST).is_ok());
        assert!(byte(&mut cache, SECOND).is_ok());
        let target = FIRST + 2;
        cache.invalidate(target, 1);
        dunitfs_io::write_partition_blocks(DEVICE, START, BLOCKS, target, &[0xc9; BLOCK_SIZE]).unwrap();
        let mut actual = [0; 2 * BLOCK_SIZE];
        assert_eq!(cache.read_from_run(DEVICE, START, BLOCKS, target, 64, 0, &mut actual), Ok(actual.len()));
        assert_eq!(&actual[..BLOCK_SIZE], &[0xc9; BLOCK_SIZE]);
        assert_eq!(&actual[BLOCK_SIZE..], &[(START + target + 1) as u8; BLOCK_SIZE]);
        assert_eq!(byte(&mut cache, FIRST), Ok((START + FIRST) as u8));
        assert_eq!(byte(&mut cache, SECOND), Ok((START + SECOND) as u8));
        assert_eq!(DISK.lock().unwrap().reads.as_slice(),
                   &[(FIRST, 32768), (SECOND, 32768), (target, 2 * BLOCK_SIZE)]);
    }

    #[test]
    fn short_refill_keeps_the_recent_window_and_never_serves_partial_data() {
        let _test = TEST_LOCK.lock().unwrap();
        let mut cache = fixture();
        assert!(byte(&mut cache, FIRST).is_ok());
        assert!(byte(&mut cache, SECOND).is_ok());
        assert!(byte(&mut cache, FIRST).is_ok());
        DISK.lock().unwrap().short_read = Some(START + THIRD);
        assert_eq!(byte(&mut cache, THIRD), Err(DunitFsError::Io));
        assert_eq!(byte(&mut cache, FIRST + 1), Ok((START + FIRST + 1) as u8));
        DISK.lock().unwrap().short_read = None;
        assert_eq!(byte(&mut cache, THIRD), Ok((START + THIRD) as u8));
        assert_eq!(DISK.lock().unwrap().reads.as_slice(),
                   &[(FIRST, 32768), (SECOND, 32768), (THIRD, 32768), (THIRD, 32768)]);
    }
}

#[test]
fn pci_address_data_pairs_and_command_updates_survive_contending_readers() {
    let _test = TEST_LOCK.lock().unwrap();
    reset();
    for device in 0..4 {
        HARDWARE
            .lock()
            .unwrap()
            .config
            .insert(0x80000004 | device << 11, 0xa0000000);
    }
    std::thread::scope(|scope| {
        for device in 0..4u8 {
            scope.spawn(move || {
                let pci = pci_device(device);
                for iteration in 0..2000 {
                    drivers::pci::enable_mmio_bus_master(pci);
                    assert_eq!(
                        drivers::pci::read_config(0, device, 0, 4),
                        if iteration == 0 {
                            0xa0000006
                        } else {
                            0xa0000007
                        }
                    );
                    drivers::pci::enable_io_bus_master(pci);
                    assert_eq!(drivers::pci::read_config(0, device, 0, 4), 0xa0000007);
                }
            });
        }
    });
}

#[test]
fn pci_bar_probe_restores_address_and_keeps_pending_w1c_status() {
    let _test = TEST_LOCK.lock().unwrap();
    reset();
    {
        let mut h = HARDWARE.lock().unwrap();
        h.config.insert(0x80000004, 0xa0000007);
        h.config.insert(0x80000010, 0xc0000000);
        h.masks.insert(0x80000010, 0xff000000);
    }
    let info = drivers::pci::read_bar_info(pci_device(0), 0);
    assert_eq!(info.bar, drivers::pci::PciBar::Memory32(0xc0000000));
    assert_eq!(info.size, 1 << 24);
    assert_eq!(drivers::pci::read_config(0, 0, 0, 4), 0xa0000007);
    assert_eq!(drivers::pci::read_config(0, 0, 0, 0x10), 0xc0000000);
}

#[test]
fn quiesced_memory_probe_never_sizes_an_active_or_decode_stuck_function() {
    let _test = TEST_LOCK.lock().unwrap();
    use drivers::pci::*;
    for (command_bits, sticky) in [(7, 0), (3, 2)] {
        reset();
        {
            let mut h = HARDWARE.lock().unwrap();
            h.config.insert(0x80000004, 0xa0000000 | command_bits);
            h.config.insert(0x80000010, 0xc0000000);
            h.masks.insert(0x80000010, 0xfffff000);
            h.pci_sticky_command = sticky;
        }
        let dev = pci_device(0);
        let bar = read_assigned_memory_bar(dev, 0).unwrap();
        assert_eq!(bar, PciBar::Memory32(0xc0000000));
        assert!(probe_quiesced_memory_bar(dev, 0, bar).is_none());
        let h = HARDWARE.lock().unwrap();
        assert_eq!(h.pci_mask_writes, 0);
        assert_eq!(h.config[&0x80000010], 0xc0000000);
        assert_eq!(h.config[&0x80000004] & 0xffff0000, 0xa0000000);
    }
}
#[test]
fn quiesced_memory_probe_checks_64_bit_identity_size_and_restore() {
    let _test = TEST_LOCK.lock().unwrap();
    use drivers::pci::*;
    reset();
    {
        let mut h = HARDWARE.lock().unwrap();
        h.config.insert(0x80000004, 0xa0000002);
        h.config.insert(0x80000010, 0x80000004);
        h.config.insert(0x80000014, 1);
        h.masks.insert(0x80000010, 0xffffc004);
        h.masks.insert(0x80000014, u32::MAX);
    }
    let dev = pci_device(0);
    assert!(read_assigned_memory_bar(dev, 1).is_none());
    assert!(probe_quiesced_memory_bar(dev, 0, PciBar::Memory64(0x280000000)).is_none());
    let bar = read_assigned_memory_bar(dev, 0).unwrap();
    assert_eq!(bar, PciBar::Memory64(0x180000000));
    assert_eq!(probe_quiesced_memory_bar(dev, 0, bar), Some(PciBarInfo { bar, size: 0x4000 }));
    let h = HARDWARE.lock().unwrap();
    assert_eq!(h.pci_mask_writes, 2);
    assert_eq!(h.config[&0x80000004], 0xa0000002);
    assert_eq!(h.config[&0x80000010], 0x80000004);
    assert_eq!(h.config[&0x80000014], 1);
}
#[test]
fn quiesced_memory_probe_does_not_restore_decode_after_bad_mask_or_address() {
    let _test = TEST_LOCK.lock().unwrap();
    use drivers::pci::*;
    for (mask, base, stuck) in [(0xfffcf000, 0xc0000000, false),
        (0xffffc000, 0xc0001000, false), (0xfffff000, 0xc0000000, true)] {
        reset();
        {
            let mut h = HARDWARE.lock().unwrap();
            h.config.insert(0x80000004, 0xa0000002);
            h.config.insert(0x80000010, base);
            h.masks.insert(0x80000010, mask);
            h.pci_stuck_bar_restore = stuck;
        }
        let dev = pci_device(0);
        let bar = read_assigned_memory_bar(dev, 0).unwrap();
        assert!(probe_quiesced_memory_bar(dev, 0, bar).is_none());
        let h = HARDWARE.lock().unwrap();
        assert_eq!(h.pci_mask_writes, 1);
        assert_eq!(h.config[&0x80000004], 0xa0000000);
        assert_eq!(h.config[&0x80000010], if stuck { u32::MAX } else { base });
    }
}

#[test]
fn quiesced_io_probe_requires_master_off_decode_off_and_real_aligned_extent() {
    let _test = TEST_LOCK.lock().unwrap();
    use drivers::pci::*;
    for (cmd, sticky, mask, valid, probes) in [(7, 0, 0xffffffe1, false, 0),
        (3, 1, 0xffffffe1, false, 0), (3, 0, 0xffffffe1, true, 1),
        (3, 0, 0xffffffa1, false, 1)] {
        reset();
        {
            let mut h = HARDWARE.lock().unwrap();
            h.config.insert(0x80000004, 0xa0000000 | cmd);
            h.config.insert(0x80000010, 0xc101);
            h.masks.insert(0x80000010, mask);
            h.pci_sticky_command = sticky;
        }
        let dev = pci_device(0);
        assert_eq!(read_assigned_io_bar(dev, 0), Some(0xc100));
        assert!(probe_quiesced_io_bar(dev, 0, 0xc200).is_none());
        let outcome = probe_quiesced_io_bar(dev, 0, 0xc100);
        assert_eq!(outcome, valid.then_some(PciBarInfo { bar: PciBar::Io(0xc100), size: 32 }));
        let h = HARDWARE.lock().unwrap();
        assert_eq!(h.pci_mask_writes, probes);
        assert_eq!(h.config[&0x80000010], 0xc101);
        assert_eq!(h.config[&0x80000004] & 0xffff0000, 0xa0000000);
    }
}

mod initrd {
    include!("../kernel/src/initrd.rs");
    fn archive() -> &'static [u8] {
        let mut bytes = b"DUNITRD1".to_vec();
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&9u32.to_le_bytes());
        bytes.extend_from_slice(&3u32.to_le_bytes());
        bytes.extend_from_slice(b"/app/test");
        bytes.extend_from_slice(b"ELF");
        Box::leak(bytes.into_boxed_slice())
    }
    #[test]
    fn every_truncation_is_rejected_and_complete_data_is_zero_copy() {
        let bytes = archive();
        for length in 0..bytes.len() {
            assert!(matches!(parse_archive(&bytes[..length]), Err(LoadError::Truncated)));
        }
        let parsed = parse_archive(bytes).unwrap();
        assert_eq!(parsed.file_count(), 1);
        assert_eq!(parsed.entries()[0].name, "/app/test");
        assert_eq!(parsed.entries()[0].data.as_ptr(), bytes[29..].as_ptr());
    }
    #[test]
    fn repeat_initialization_and_parallel_readers_keep_one_immutable_archive() {
        let _test = crate::TEST_LOCK.lock().unwrap();
        let bytes = archive();
        set_module(bytes.as_ptr(), bytes.len());
        assert_eq!(init(), Ok(1));
        let pointer = get_initrd().unwrap() as *const Initrd as usize;
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(move || {
                    for _ in 0..1000 {
                        assert_eq!(init(), Ok(1));
                        assert_eq!(file_count(), 1);
                        assert_eq!(get_initrd().unwrap() as *const Initrd as usize, pointer);
                    }
                });
            }
        });
    }

    #[test]
    fn rejects_an_unrecognizable_header_and_an_invalid_entry_name() {
        let mut corrupted = archive().to_vec();
        corrupted[0] = b'X';
        assert!(matches!(parse_archive(Box::leak(corrupted.into_boxed_slice())), Err(LoadError::InvalidSignature)));
        let mut corrupted = archive().to_vec();
        corrupted[20] = 0xff;
        assert!(matches!(parse_archive(Box::leak(corrupted.into_boxed_slice())), Err(LoadError::InvalidName)));
    }
}
