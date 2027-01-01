//! Exercise real PCI discovery/cache code against a simulated config fabric.
//! No VM, hardware port, BAR sizing or device-register writes are used.
#[allow(dead_code)]
#[path = "../kernel/src/arch/mod.rs"]
mod arch;
#[allow(dead_code)]
#[path = "../kernel/src/sync.rs"]
mod sync;
#[allow(dead_code)]
#[path = "../kernel/src/drivers/virtio_pci_caps.rs"]
mod virtio_pci_caps;
#[allow(dead_code)]
#[path = "../kernel/src/drivers/pci.rs"]
mod pci;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

static TEST: Mutex<()> = Mutex::new(());
mod serial {
    pub fn write_dec(_: u64) {}
    pub fn write_hex(_: u64, _: usize) {}
    pub fn write_hex16(_: u16) {}
    pub fn write_hex8(_: u8) {}
}
fn serial_write(_: &str) {}
mod drivers {
    pub mod registry {
        pub enum DeviceClass { Bus }
        pub fn register(_: &str, _: DeviceClass, _: &str) {}
    }
}

struct Fabric {
    registers: BTreeMap<u32, u32>,
    selected: u32,
    reads: usize,
}
static FABRIC: Mutex<Fabric> = Mutex::new(Fabric {
    registers: BTreeMap::new(), selected: 0, reads: 0,
});

mod hal {
    use super::FABRIC;
    pub unsafe fn hal_outl(port: u16, value: u32) {
        assert_eq!(port, 0xcf8, "discovery must never write configuration data");
        FABRIC.lock().unwrap().selected = value;
    }
    pub unsafe fn hal_inl(port: u16) -> u32 {
        assert_eq!(port, 0xcfc);
        let mut f = FABRIC.lock().unwrap();
        f.reads += 1;
        *f.registers.get(&f.selected).unwrap_or(&u32::MAX)
    }
    pub unsafe fn hal_outw(_: u16, _: u16) { panic!("unexpected config write"); }
    pub unsafe fn hal_outb(_: u16, _: u8) { panic!("unexpected config write"); }
    pub unsafe fn hal_inw(_: u16) -> u16 { panic!("unexpected narrow config read"); }
    pub unsafe fn hal_inb(_: u16) -> u8 { panic!("unexpected narrow config read"); }
}

fn install_fabric(count: usize) {
    // All function-0 devices are directly discoverable. After the diagnostic
    // cutoff, place four distinct controllers: NVMe, xHCI, AHCI, Ethernet.
    let mut f = FABRIC.lock().unwrap();
    f.registers.clear();
    f.reads = 0;
    for n in 0..count {
        let address = 0x8000_0000 | (((n / 32) as u32) << 16) | (((n % 32) as u32) << 11);
        let class = match n {
            64 => 0x0108_0200,
            65 => 0x0c03_3000,
            66 => 0x0106_0100,
            67 => 0x0200_0000,
            _ => 0x0604_0000,
        };
        // A single-function header with no capability chain keeps the oracle
        // independent of synthetic BAR and capability-layout details.
        for (off, value) in [(0, 0x1234_8086), (4, 0), (8, class), (0x0c, 0), (0x3c, 0)] {
            f.registers.insert(address | off, value);
        }
    }
}

fn reads() -> usize { FABRIC.lock().unwrap().reads }

#[test]
fn full_snapshot_keeps_the_fast_path() {
    let _test = TEST.lock().unwrap();
    for count in [0, 1, 64] {
        install_fabric(count);
        pci::refresh_cache();
        let snapshot = pci::snapshot();
        assert_eq!((snapshot.total_devices, snapshot.stored_devices), (count, count));
        let before = reads();
        let mut visited = 0;
        pci::for_each_device(|_| visited += 1);
        assert_eq!(visited, count);
        assert_eq!(reads(), before, "complete cached discovery must not rescan");
    }
}

#[test]
fn truncated_snapshot_cannot_hide_actual_controllers() {
    let _test = TEST.lock().unwrap();
    install_fabric(68);
    pci::refresh_cache();
    let snapshot = pci::snapshot();
    assert_eq!((snapshot.total_devices, snapshot.stored_devices), (68, 64));
    let before = reads();
    let mut visited = BTreeSet::new();
    let mut controllers = Vec::new();
    pci::for_each_device(|dev| {
        assert!(visited.insert((dev.bus, dev.device, dev.function)), "duplicate discovery");
        if dev.bus == 2 {
            controllers.push((dev.device, dev.class_code, dev.subclass, dev.prog_if));
            // Real consumers may read the cache and config space during the
            // callback. Neither owner lock may remain held by enumeration.
            assert_eq!(pci::snapshot().total_devices, 68);
            assert_eq!(pci::read_config(dev.bus, dev.device, dev.function, 0), 0x1234_8086);
        }
    });
    assert_eq!(visited.len(), 68);
    assert_eq!(controllers, vec![(0,1,8,2), (1,12,3,48), (2,1,6,1), (3,2,0,0)]);
    let count = reads() - before;
    assert!((8192..=9000).contains(&count), "exactly one bounded fallback scan");
    assert_eq!(pci::snapshot().stored_devices, 64, "diagnostic API remains bounded");
}
