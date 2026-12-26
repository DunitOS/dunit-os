//! Exercise production legacy and modern VirtIO-net descriptors and DMA lifetime.

#[allow(dead_code)]
#[path = "../kernel/src/drivers/virtio_split_ring.rs"]
mod virtio_split_ring;
#[allow(dead_code)]
#[path = "../kernel/src/drivers/virtio_pci_caps.rs"]
mod virtio_pci_caps;
#[allow(dead_code)]
#[path = "../kernel/src/drivers/virtio_modern_pci.rs"]
mod virtio_modern_pci;
#[path = "../kernel/src/drivers/dma.rs"]
mod dma;
#[path = "../kernel/src/drivers/net/receive.rs"]
mod receive;
#[allow(dead_code)]
#[path = "../kernel/src/drivers/net/rings.rs"]
mod rings;
#[path = "../kernel/src/drivers/net/virtio_net.rs"]
mod virtio_net;

use drivers::pci::{PciCapabilities, PciDevice};
use packet::{Hardware, StartError};
use std::cell::RefCell;
use std::ptr::{read_volatile, write_volatile};
use virtio_net::{probe, Controller};

const BASE: u16 = 0xc100;
const ORIGINAL_COMMAND: u16 = 0x0007;
const MAC: [u8; 6] = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
const MAC_AND_STATUS: u32 = (1 << 5) | (1 << 16);
const QUEUE_SIZE: u16 = 16;
const PAGE_SIZE: usize = 4096;

mod packet {
    use super::rings::{Counters, Error};

    #[derive(Debug)]
    pub enum StartError {
        NoMemory,
        Device,
        Quarantined,
    }

    pub trait Hardware {
        fn mac(&self) -> [u8; 6];
        fn link_up(&mut self) -> bool;
        fn failed(&self) -> bool;
        fn counters(&self) -> &Counters;
        fn rx_drops(&self) -> u64;
        fn tx_errors(&self) -> u64;
        fn tx_ready(&self) -> bool;
        fn rx_frame(&self, index: usize) -> Option<&[u8]>;
        fn consume_rx(&mut self, count: usize);
        fn submit_packet(&mut self, frame: &[u8]) -> Result<(), Error>;
        fn poll(&mut self);
        fn stop(&mut self) -> bool;
    }
}

struct Allocation {
    physical: usize,
    words: Box<[u64]>,
    freed: usize,
    published: bool,
}

impl Allocation {
    fn contains(&self, physical: usize) -> bool {
        (self.physical..self.physical + self.words.len() * 8).contains(&physical)
    }
}

struct ModernFixture {
    feature_page: usize,
    driver_page: usize,
    features: [u32;2],
    addresses: [[u32;6];2],
    enabled: [bool;2],
    mac: [u8;6],
    generation: u8,
    link: bool,
    fail_tx_address: bool,
    bad_notify: bool,
    msi: bool,
    notifications: [usize;2],
}
impl ModernFixture {
    fn new() -> Self { Self { feature_page: 0, driver_page: 0, features: [0;2],
        addresses: [[0x123000,0,0x124000,0,0x125000,0],[0x456000,0,0x457000,0,0x458000,0]],
        enabled:[true;2],mac:MAC,generation:0,link:true,fail_tx_address:false,bad_notify:false,msi:false,notifications:[0;2] } }
}
struct Fixture {
    modern: Option<ModernFixture>,
    command: u16,
    assigned_base: u32,
    status: u8,
    queue: usize,
    pfns: [u32; 2],
    features: u32,
    reset_stuck: bool,
    stale_pfns_after_reset: bool,
    bad_feature_readback: bool,
    selector_fail_after: Option<usize>,
    selections: usize,
    resets: usize,
    bar_probes: usize,
    probe_fails: bool,
    clock_ns: u64,
    allocations: Vec<Allocation>,
}

impl Fixture {
    const fn new() -> Self {
        Self {
            modern: None,
            command: ORIGINAL_COMMAND,
            assigned_base: BASE as u32,
            status: 7,
            queue: 0,
            pfns: [0x123, 0x456], // inherited firmware queue addresses
            features: 0,
            reset_stuck: false,
            stale_pfns_after_reset: false,
            bad_feature_readback: false,
            selector_fail_after: None,
            selections: 0,
            resets: 0,
            bar_probes: 0,
            probe_fails: false,
            clock_ns: 0,
            allocations: Vec::new(),
        }
    }

    fn queue_address(&mut self, index: usize) -> usize {
        let phys = self.modern.as_ref().map_or(self.pfns[index] as usize * PAGE_SIZE,
            |m| (u64::from(m.addresses[index][0]) | (u64::from(m.addresses[index][1]) << 32)) as usize);
        self.virtual_address(phys)
    }

    fn virtual_address(&mut self, physical: usize) -> usize {
        let allocation = self
            .allocations
            .iter_mut()
            .find(|a| a.contains(physical))
            .unwrap();
        allocation.words.as_mut_ptr() as usize + (physical - allocation.physical)
    }
}

thread_local! {
    static DEVICE: RefCell<Fixture> = const { RefCell::new(Fixture::new()) };
}

fn with_device<T>(operation: impl FnOnce(&mut Fixture) -> T) -> T {
    DEVICE.with(|state| operation(&mut state.borrow_mut()))
}

mod drivers {
    pub mod pci {
        use crate::{with_device, BASE};

        #[derive(Clone, Copy)]
        pub struct PciCapabilities {
            pub first_pointer: u8,
        }

        #[derive(Clone, Copy)]
        pub struct PciDevice {
            pub vendor_id: u16,
            pub device_id: u16,
            pub class_code: u8,
            pub subclass: u8,
            pub bus: u8,
            pub device: u8,
            pub function: u8,
            pub capabilities: PciCapabilities,
        }

        pub struct PciBarInfo { pub size: u64 }

        pub fn command(_: PciDevice) -> u16 {
            with_device(|state| state.command)
        }

        pub fn set_command_checked(_: PciDevice, command: u16) -> bool {
            with_device(|state| {
                // New master enable may only use previously published private
                // RX/TX pages. Leaving inherited BME on through reset is okay.
                if command & 4 != 0 && state.command & 4 == 0 {
                    if let Some(m) = state.modern.as_ref() {
                        assert_eq!(m.enabled,[true;2]); assert_eq!(state.status,11);
                        assert!(m.addresses.iter().all(|q| q[0] != 0 && state.allocations.iter().any(|a| a.physical == q[0] as usize && a.published)));
                    } else {
                        assert!(state.pfns.iter().all(|&pfn| pfn != 0 && state.allocations.iter().any(|a| a.physical == pfn as usize * crate::PAGE_SIZE && a.published)));
                        assert_eq!(state.status, 3);
                    }
                }
                state.command = command;
                true
            })
        }

        pub fn read_config(_: u8, _: u8, _: u8, offset: u8) -> u32 {
            with_device(|state| {
                if let Some(m) = state.modern.as_ref() {
                    return match offset {
                        0 => 0x10411af4, 4 => 1 << 20 | u32::from(state.command), 8 => 0x02000001,
                        0x0c => 0, 0x34 => 0x40, 0x10|0x14|0x18|0x1c|0x24 => 0,
                        0x20 => 0x10000004,
                        0x40 => 0x01105009, 0x44 => 4, 0x48 => 0, 0x4c => 0x1000,
                        0x50 => 0x02146409, 0x54 => 4, 0x58 => 0x3000, 0x5c => 0x1000, 0x60 => 4,
                        0x64 => 0x03107409, 0x68 => 4, 0x6c => 0x1000, 0x70 => 0x1000,
                        0x74 => 0x04108409, 0x78 => 4, 0x7c => 0x2000, 0x80 => 0x1000,
                        0x84 => if m.msi {0x05149809} else {0x05140009}, 0x98 => 0x00010005,
                        _ => panic!("modern discovery must not touch PCI_CFG data or unknown field {offset:#x}"),
                    };
                }
                match offset { 0x08 => 0, 0x40 => (1 << 31) | 0x11, _ => panic!("unexpected PCI configuration read {offset:#x}") }
            })
        }
        pub fn virtio_cfg_access(_: PciDevice, access: crate::virtio_pci_caps::ConfigAccess, write: Option<u32>) -> Option<u32> {
            assert_eq!(access.selector,0x84); assert_eq!(access.bar,4);
            let (at,width)=(access.offset,access.width);
            with_device(|state| {
                let m=state.modern.as_mut().expect("modern-only access");
                let q=state.queue;
                match (at,width,write) {
                    (0,4,Some(v))=>m.feature_page=v as usize,
                    (0,4,None)=>return Some(m.feature_page as u32),
                    (4,4,None)=>return Some(if m.feature_page==0 {crate::MAC_AND_STATUS | (1<<15) | (1<<27)} else {1}),
                    (8,4,Some(v))=>m.driver_page=v as usize,
                    (8,4,None)=>return Some(m.driver_page as u32),
                    (12,4,Some(v))=>m.features[m.driver_page]=v,
                    (12,4,None)=>return Some(m.features[m.driver_page] ^ u32::from(state.bad_feature_readback)),
                    (16|26,2,Some(v))=>assert_eq!(v,0xffff),
                    (16|26,2,None)=>return Some(0xffff),
                    (18,2,None)=>return Some(2),
                    (20,1,Some(v))=>{
                        if v==0 { assert_eq!(state.command&4,0); state.resets+=1;
                            if state.reset_stuck {return Some(0);} m.enabled=[false;2]; m.features=[0;2]; }
                        else if v==15 { assert_eq!(state.command&0x404,0x404); assert_eq!(m.enabled,[true;2]); }
                        state.status=v as u8;
                    }
                    (20,1,None)=>return Some(u32::from(state.status)),
                    (21,1,None)=>return Some(u32::from(m.generation)),
                    (22,2,Some(v))=>{state.selections+=1; if !state.selector_fail_after.is_some_and(|n|state.selections>=n){state.queue=v as usize;}},
                    (22,2,None)=>return Some(q as u32),
                    (24,2,None)=>return Some(u32::from(crate::QUEUE_SIZE)),
                    (28,2,Some(v))=>{assert_eq!(state.command&4,0);assert_ne!(m.addresses[q][0],0);m.enabled[q]=v==1;},
                    (28,2,None)=>return Some(u32::from(m.enabled[q])),
                    (30,2,None)=>return Some(if m.bad_notify&&q==1 {65535} else {q as u32}),
                    (32..=52,4,Some(v))=>{
                        assert_eq!(state.command&4,0);let i=(at as usize-32)/4;
                        if m.fail_tx_address&&q==1&&i==0&&v!=0 {state.reset_stuck=true;return Some(0);}
                        if state.stale_pfns_after_reset&&v==0&&m.addresses[q][i]!=0 {return Some(0);}
                        m.addresses[q][i]=v;
                        if i==0&&v!=0 {state.allocations.iter_mut().find(|a|a.physical==v as usize).unwrap().published=true;}
                    }
                    (32..=52,4,None)=>return Some(m.addresses[q][(at as usize-32)/4]),
                    (0x1000,1,None)=>return Some(0),
                    (0x2000..=0x2005,1,None)=>return Some(u32::from(m.mac[(at-0x2000) as usize])),
                    (0x2006,2,None)=>return Some(u32::from(m.link)),
                    (0x3000|0x3004,2,Some(v))=>{assert_eq!(state.status,15);assert_eq!(state.command&0x404,0x404);assert_eq!(v,(at-0x3000)/4);m.notifications[v as usize]+=1;},
                    _=>panic!("bad modern device window access {at:#x}/{width} {write:?}"),
                }
                Some(0)
            })
        }

        pub fn read_assigned_io_bar(_: PciDevice, index: u8) -> Option<u32> {
            (index == 0).then(|| with_device(|state| state.assigned_base))
        }
        pub fn probe_quiesced_io_bar(_: PciDevice, index: u8, address: u32) -> Option<PciBarInfo> {
            with_device(|state| {
                assert_eq!(state.command & 4, 0);
                assert_eq!(state.status, 0);
                assert_eq!(state.pfns, [0; 2]);
                assert_eq!(address, u32::from(BASE));
                assert_eq!(index, 0);
                assert_ne!(state.resets, 0);
                state.bar_probes += 1;
                (!state.probe_fails).then_some(PciBarInfo { size: 32 })
            })
        }
    }
}

mod hal {
    use crate::{with_device, BASE, MAC, MAC_AND_STATUS, QUEUE_SIZE};

    pub unsafe fn hal_inb(port: u16) -> u8 {
        match port - BASE {
            18 => with_device(|state| state.status),
            19 => 0,
            offset @ 20..=25 => MAC[usize::from(offset - 20)],
            _ => panic!("unexpected input byte {port:#x}"),
        }
    }

    pub unsafe fn hal_inw(port: u16) -> u16 {
        match port - BASE {
            12 => QUEUE_SIZE,
            14 => with_device(|state| state.queue as u16),
            26 => 1,
            _ => panic!("unexpected input word {port:#x}"),
        }
    }

    pub unsafe fn hal_inl(port: u16) -> u32 {
        match port - BASE {
            0 => MAC_AND_STATUS | (1 << 15) | (1 << 27),
            4 => with_device(|state| if state.bad_feature_readback { state.features ^ 1 } else { state.features }),
            8 => with_device(|state| state.pfns[state.queue]),
            _ => panic!("unexpected input dword {port:#x}"),
        }
    }

    pub unsafe fn hal_outb(port: u16, status: u8) {
        assert_eq!(port - BASE, 18);
        with_device(|state| {
            if status == 0 {
                state.resets += 1;
                if state.reset_stuck { return; }
                if !state.stale_pfns_after_reset { state.pfns.fill(0); }
            }
            state.status = status;
        });
    }

    pub unsafe fn hal_outw(port: u16, value: u16) {
        match port - BASE {
            14 => with_device(|state| {
                state.selections += 1;
                if !state.selector_fail_after.is_some_and(|count| state.selections >= count) {
                    state.queue = usize::from(value);
                }
            }),
            16 => with_device(|state| {
                assert!(value < 2);
                assert_ne!(state.command & 4, 0);
                assert_eq!(state.status, 7);
            }),
            _ => panic!("unexpected output word {port:#x}"),
        }
    }

    pub unsafe fn hal_outl(port: u16, value: u32) {
        with_device(|state| match port - BASE {
            4 => state.features = value,
            8 => {
                assert_eq!(state.command & 4, 0);
                state.pfns[state.queue] = value;
                let allocation = state.allocations.iter_mut().find(|a| a.physical == value as usize * crate::PAGE_SIZE).unwrap();
                allocation.published = true;
            }
            _ => panic!("unexpected output dword {port:#x}"),
        });
    }
}

mod clock {
    use crate::with_device;

    pub fn monotonic_ns() -> u64 {
        with_device(|state| {
            state.clock_ns += 10_000;
            state.clock_ns
        })
    }
}

mod memory {
    pub mod pmm {
        use crate::{with_device, Allocation, PAGE_SIZE};

        pub struct PhysicalAddress(pub usize);
        pub struct Pmm;

        pub fn get_pmm() -> Option<&'static Pmm> {
            Some(&Pmm)
        }

        impl PhysicalAddress {
            pub fn as_usize(&self) -> usize {
                self.0
            }
        }

        impl Pmm {
            pub fn alloc_contiguous_below(
                &self,
                pages: usize,
                limit: usize,
            ) -> Option<PhysicalAddress> {
                with_device(|state| {
                    let physical = state.allocations.len() * 0x100000 + PAGE_SIZE;
                    assert!(physical + pages * PAGE_SIZE <= limit);
                    state.allocations.push(Allocation {
                        physical,
                        words: vec![0; pages * (PAGE_SIZE / 8)].into_boxed_slice(),
                        freed: 0,
                        published: false,
                    });
                    Some(PhysicalAddress(physical))
                })
            }

            pub fn free_frame(&self, address: PhysicalAddress) {
                with_device(|state| {
                    let index = state
                        .allocations
                        .iter()
                        .position(|a| a.contains(address.0))
                        .unwrap();
                    if state.allocations[index].published {
                        assert_eq!(state.command & 4, 0);
                        assert_eq!(state.status, 0);
                        if let Some(m)=state.modern.as_ref() {assert_eq!(m.addresses,[[0;6];2]);assert_eq!(m.enabled,[false;2]);}
                        else {assert_eq!(state.pfns, [0; 2]);}
                    }
                    let allocation = &mut state.allocations[index];
                    allocation.freed += 1;
                    assert!(allocation.freed <= allocation.words.len() * 8 / PAGE_SIZE);
                });
            }
        }
    }

    pub mod vmm {
        use crate::with_device;

        pub fn phys_to_virt(address: usize) -> usize {
            with_device(|state| state.virtual_address(address))
        }
    }
}

fn serial_write(_: &str) {}

fn device() -> PciDevice {
    with_device(|state| *state = Fixture::new());
    PciDevice {
        vendor_id: 0x1af4,
        device_id: 0x1000,
        class_code: 2,
        subclass: 0,
        bus: 0,
        device: 3,
        function: 0,
        capabilities: PciCapabilities { first_pointer: 0 },
    }
}

fn modern_device() -> PciDevice {
    let mut dev=device(); dev.device_id=0x1041;
    with_device(|state| {state.modern=Some(ModernFixture::new());state.status=15;});
    dev
}

unsafe fn descriptor(base: usize, index: usize) -> (usize, u32, u16, u16) {
    let entry = base + index * 16;
    (
        read_volatile(entry as *const u64) as usize,
        read_volatile((entry + 8) as *const u32),
        read_volatile((entry + 12) as *const u16),
        read_volatile((entry + 14) as *const u16),
    )
}

unsafe fn complete(base: usize, index: u16, id: u32, bytes: u32) {
    let used = base + PAGE_SIZE;
    let entry = used + 4 + usize::from(index % QUEUE_SIZE) * 8;
    write_volatile(entry as *mut u32, id);
    write_volatile((entry + 4) as *mut u32, bytes);
    write_volatile((used + 2) as *mut u16, index.wrapping_add(1));
}

#[test]
fn probe_reads_config_without_restoring_firmware_dma() {
    let mut dev = device();
    assert_eq!(probe(dev), Some((MAC, true)));
    assert_eq!(with_device(|state| state.command), ORIGINAL_COMMAND & !4);
    assert_eq!(with_device(|state| (state.pfns, state.status)), ([0; 2], 0));

    dev.capabilities.first_pointer = 0x40;
    assert_eq!(probe(dev), None);
    assert!(matches!(Controller::start(dev), Err(StartError::Device)));
    assert!(with_device(|state| state.allocations.is_empty()));
}

#[test]
fn legacy_header_and_payload_use_separate_descriptors_in_both_directions() {
    let mut driver = Controller::start(device()).unwrap();
    assert_eq!(driver.mac(), MAC);
    assert!(driver.link_up());
    assert_eq!(with_device(|state| state.features), MAC_AND_STATUS);

    let frame = [0x42; 60];
    let rx = with_device(|state| state.queue_address(0));
    let (_, length, flags, next) = unsafe { descriptor(rx, 0) };
    assert_eq!((length, flags, next), (10, 3, 1));
    let (payload, length, flags, _) = unsafe { descriptor(rx, 1) };
    assert_eq!((length, flags), (1514, 2));
    unsafe {
        let address = memory::vmm::phys_to_virt(payload) as *mut u8;
        std::ptr::copy_nonoverlapping(frame.as_ptr(), address, 42);
        complete(rx, 0, 0, 52);
    }
    driver.poll();
    let received = driver.rx_frame(0).unwrap();
    assert_eq!(&received[..42], &frame[..42]);
    assert_eq!(&received[42..], &[0; 18]);
    assert_eq!(driver.rx_drops(), 0);
    driver.consume_rx(1);
    assert_eq!(driver.rx_frame(0), None);

    for _ in 0..QUEUE_SIZE / 2 {
        driver.submit_packet(&frame).unwrap();
    }
    assert!(!driver.tx_ready());
    assert_eq!(driver.submit_packet(&frame), Err(rings::Error::Full));
    assert_eq!(driver.tx_errors(), 1);
    let tx = with_device(|state| state.queue_address(1));
    let (header, length, flags, next) = unsafe { descriptor(tx, 0) };
    assert_eq!((length, flags, next), (10, 1, 1));
    let (payload, length, flags, _) = unsafe { descriptor(tx, 1) };
    assert_eq!((length, flags), (60, 0));
    unsafe {
        let header = memory::vmm::phys_to_virt(header) as *const u8;
        let payload = memory::vmm::phys_to_virt(payload) as *const u8;
        assert_eq!(std::slice::from_raw_parts(header, 10), &[0; 10]);
        assert_eq!(std::slice::from_raw_parts(payload, 60), &frame);
        complete(tx, 0, 0, 0);
    }
    driver.poll();
    assert!(driver.tx_ready());
    assert_eq!(driver.counters().tx_completed, 1);
    assert!(driver.stop());
    drop(driver);
    assert!(with_device(|state| state
        .allocations
        .iter()
        .all(|a| a.freed == a.words.len() * 8 / PAGE_SIZE)));
}

#[test]
fn duplicate_rx_completion_does_not_repost_the_buffer() {
    let mut driver = Controller::start(device()).unwrap();
    let rx = with_device(|state| state.queue_address(0));
    let avail_index = (rx + usize::from(QUEUE_SIZE) * 16 + 2) as *const u16;
    let initial_index = unsafe { read_volatile(avail_index) };
    unsafe {
        complete(rx, 0, 0, 70);
        complete(rx, 1, 0, 70);
    }
    driver.poll();
    assert!(driver.failed());
    assert_eq!(with_device(|state| state.command) & 4, 0);
    assert_eq!(unsafe { read_volatile(avail_index) }, initial_index);
    assert_eq!(driver.counters().rx_packets, 1);
}

#[test]
fn duplicate_tx_completion_cannot_complete_another_buffer() {
    let mut driver = Controller::start(device()).unwrap();
    for _ in 0..2 {
        driver.submit_packet(&[0x42; 60]).unwrap();
    }
    let tx = with_device(|state| state.queue_address(1));
    unsafe {
        complete(tx, 0, 0, 0);
        complete(tx, 1, 0, 0);
    }
    driver.poll();
    assert!(driver.failed());
    assert!(!driver.tx_ready());
    assert_eq!(with_device(|state| state.command) & 4, 0);
    assert_eq!(driver.counters().tx_completed, 1);
}

#[test]
fn invalid_completion_masks_dma_and_unconfirmed_reset_retains_device_memory() {
    let mut driver = Controller::start(device()).unwrap();
    let rx = with_device(|state| state.queue_address(0));
    unsafe { complete(rx, 0, 1, 70) };
    driver.poll();
    assert!(driver.failed());
    assert_eq!(with_device(|state| state.command) & 4, 0);
    assert_eq!(driver.rx_frame(0), None);

    with_device(|state| state.reset_stuck = true);
    assert!(!driver.stop());
    drop(driver);
    with_device(|state| {
        assert_eq!(state.command & 4, 0);
        assert_eq!(state.allocations[0].freed, 0);
        assert_eq!(state.allocations[1].freed, 0);
        let cpu_queue = &state.allocations[2];
        assert_eq!(cpu_queue.freed, cpu_queue.words.len() * 8 / PAGE_SIZE);
    });
}

#[test]
fn inherited_reset_or_pfn_clear_failure_never_probes_or_allocates() {
    for (stuck_reset, stale_pfns) in [(true, false), (false, true)] {
        let dev = device();
        with_device(|state| { state.reset_stuck = stuck_reset; state.stale_pfns_after_reset = stale_pfns; });
        assert!(matches!(Controller::start(dev), Err(StartError::Quarantined)));
        with_device(|state| {
            assert_eq!(state.bar_probes, 0);
            assert_eq!(state.command & 7, 0);
            assert_eq!(state.allocations.len(), 0);
            assert_eq!(state.pfns, [0x123, 0x456]);
            assert_eq!(state.status, if stuck_reset { 7 } else { 0 });
        });
    }
}

#[test]
fn status_zero_with_stale_queue_addresses_quarantines_all_device_backing() {
    let mut driver = Controller::start(device()).unwrap();
    let pfns = with_device(|state| { state.stale_pfns_after_reset = true; state.pfns });
    assert!(!driver.stop());
    assert!(!driver.stop());
    drop(driver);
    with_device(|state| {
        assert_eq!(state.status, 0);
        assert_eq!(state.pfns, pfns);
        assert_eq!(state.command & 7, 0);
        assert_eq!(state.allocations[0].freed, 0);
        assert_eq!(state.allocations[1].freed, 0);
        assert!(!state.allocations[2].published);
        assert_eq!(state.allocations[2].freed, state.allocations[2].words.len() * 8 / PAGE_SIZE);
    });
}

#[test]
fn wrong_selector_and_bad_feature_confirmation_do_not_admit_a_queue() {
    let dev = device();
    with_device(|state| state.selector_fail_after = Some(1));
    assert!(matches!(Controller::start(dev), Err(StartError::Quarantined)));
    with_device(|state| { assert_eq!(state.bar_probes, 0); assert_eq!(state.command & 7, 0); assert!(state.allocations.is_empty()); });
    let dev = device();
    with_device(|state| state.bad_feature_readback = true);
    assert!(matches!(Controller::start(dev), Err(StartError::Device)));
    with_device(|state| {
        assert_eq!(state.status, 0);
        assert_eq!(state.pfns, [0; 2]);
        assert_eq!(state.command & 4, 0);
        assert_eq!(state.resets, 2);
        assert_eq!(state.bar_probes, 1);
        assert!(state.allocations.is_empty());
    });
}

#[test]
fn tx_completion_with_nonzero_device_written_length_is_never_acknowledged_or_reused() {
    for length in [1, 60, u32::MAX] {
        let mut driver = Controller::start(device()).unwrap();
        driver.submit_packet(&[0x42; 60]).unwrap();
        driver.submit_packet(&[0x24; 60]).unwrap();
        let tx = with_device(|state| state.queue_address(1));
        let before = unsafe { descriptor(tx, 0) };
        unsafe { complete(tx, 0, 0, length) };
        driver.poll();
        assert!(driver.failed());
        assert!(!driver.tx_ready());
        assert_eq!(driver.counters().tx_completed, 0);
        assert_eq!(driver.submit_packet(&[0x93; 60]), Err(rings::Error::Completion));
        assert_eq!(unsafe { descriptor(tx, 0) }, before);
        assert_eq!(with_device(|state| state.command) & 4, 0);
        assert!(driver.stop());
    }
}

#[test]
fn unconfirmed_io_bar_probe_is_quarantined_without_allocating_or_reenabling_decode() {
    let dev = device();
    with_device(|state| state.probe_fails = true);
    assert!(matches!(Controller::start(dev), Err(StartError::Quarantined)));
    with_device(|state| {
        assert_eq!(state.bar_probes, 1);
        assert_eq!(state.resets, 1);
        assert_eq!(state.pfns, [0; 2]);
        assert_eq!(state.status, 0);
        assert_eq!(state.command & 7, 0);
        assert!(state.allocations.is_empty());
    });
}

#[test]
fn unaligned_inherited_bar_never_accesses_legacy_header() {
    let dev = device();
    with_device(|state| state.assigned_base += 4);
    assert!(matches!(Controller::start(dev), Err(StartError::Device)));
    with_device(|state| {
        assert_eq!(state.command, ORIGINAL_COMMAND);
        assert_eq!(state.resets, 0);
        assert_eq!(state.bar_probes, 0);
        assert_eq!(state.status, 7);
        assert!(state.allocations.is_empty());
    });
}

#[test]
fn modern_probe_and_exact_version1_header_packet_retirement() {
    let dev=modern_device(); assert_eq!(probe(dev),Some((MAC,true)));
    with_device(|s| {assert_eq!(s.command,ORIGINAL_COMMAND&!4);assert_eq!(s.modern.as_ref().unwrap().addresses,[[0;6];2]);assert!(s.allocations.is_empty());assert_eq!(s.bar_probes,0);});
    let mut ctrl=Controller::start(dev).unwrap(); assert_eq!(ctrl.mac(),MAC);assert!(ctrl.link_up());
    with_device(|s| {let m=s.modern.as_ref().unwrap();assert_eq!(m.features,[MAC_AND_STATUS,1]);assert_eq!(m.enabled,[true;2]);assert_eq!(m.notifications,[1,0]);assert_eq!(s.bar_probes,0);});
    let rx=with_device(|s|s.queue_address(0));let tx=with_device(|s|s.queue_address(1));
    let (header,len,flags,next)=unsafe{descriptor(rx,0)};assert_eq!((len,flags,next),(12,3,1));
    let (packet,len,flags,_)=unsafe{descriptor(rx,1)};assert_eq!((packet-header,len,flags),(12,1514,2));
    let frame=[0x42;60]; unsafe {std::ptr::copy_nonoverlapping(frame.as_ptr(),memory::vmm::phys_to_virt(packet) as *mut u8,42);complete(rx,0,0,54);}
    ctrl.poll();assert_eq!(&ctrl.rx_frame(0).unwrap()[..42],&frame[..42]);assert_eq!(&ctrl.rx_frame(0).unwrap()[42..],&[0;18]);ctrl.consume_rx(1);
    ctrl.submit_packet(&frame).unwrap();let (h,l,f,n)=unsafe{descriptor(tx,0)};assert_eq!((l,f,n),(12,1,1));let (p,l,f,_)=unsafe{descriptor(tx,1)};assert_eq!((p-h,l,f),(12,60,0));
    unsafe{assert_eq!(std::slice::from_raw_parts(memory::vmm::phys_to_virt(h) as *const u8,12),&[0;12]);assert_eq!(std::slice::from_raw_parts(memory::vmm::phys_to_virt(p) as *const u8,60),&frame);complete(tx,0,0,0);}
    ctrl.poll();assert_eq!(ctrl.counters().tx_completed,1);assert!(ctrl.stop());drop(ctrl);
    with_device(|s|{assert_eq!(s.command,ORIGINAL_COMMAND&!4);assert_eq!(s.modern.as_ref().unwrap().addresses,[[0;6];2]);assert!(s.allocations.iter().all(|a|a.freed==a.words.len()*8/PAGE_SIZE));});
}
#[test]
fn modern_link_change_allowed_but_changed_mac_fails_closed() {
    let mut ctrl=Controller::start(modern_device()).unwrap();
    with_device(|s|{let m=s.modern.as_mut().unwrap();m.generation+=1;m.link=false;});ctrl.poll();assert!(!ctrl.failed());assert!(!ctrl.link_up());
    with_device(|s|{let m=s.modern.as_mut().unwrap();m.generation+=1;m.link=true;});ctrl.poll();assert!(ctrl.link_up());
    with_device(|s|{let m=s.modern.as_mut().unwrap();m.generation+=1;m.mac[5]^=1;});ctrl.poll();assert!(ctrl.failed());assert_eq!(with_device(|s|s.command)&4,0);assert!(ctrl.stop());
}
#[test]
fn modern_absent_irq_ownership_or_invalid_notify_never_allocates_dma() {
    for mode in 0..3 {let dev=modern_device();with_device(|s|match mode{0=>s.modern.as_mut().unwrap().msi=true,1=>s.modern.as_mut().unwrap().bad_notify=true,_=>s.bad_feature_readback=true});
        assert!(Controller::start(dev).is_err());assert!(with_device(|s|s.allocations.is_empty()));
        if mode==0{assert_eq!(with_device(|s|s.command),ORIGINAL_COMMAND);}else{assert_eq!(with_device(|s|s.command)&4,0);}}
}
#[test]
fn modern_partial_second_queue_publication_unconfirmed_reset_keeps_all_dma() {
    let dev=modern_device();with_device(|s|s.modern.as_mut().unwrap().fail_tx_address=true);
    assert!(matches!(Controller::start(dev),Err(StartError::Quarantined)));
    with_device(|s|{assert_eq!(s.command&4,0);assert!(s.modern.as_ref().unwrap().enabled[0]);assert_eq!(s.allocations.len(),3);assert!(s.allocations[..2].iter().all(|a|a.freed==0));assert_eq!(s.allocations[2].freed,s.allocations[2].words.len()*8/PAGE_SIZE);});
}
#[test]
fn modern_external_bme_loss_revokes_and_never_resubmits() {
    let mut ctrl=Controller::start(modern_device()).unwrap();
    let count=with_device(|s|{s.command&=!4;s.modern.as_ref().unwrap().notifications});
    assert_eq!(ctrl.submit_packet(&[0x42;60]),Err(rings::Error::Completion));assert!(ctrl.failed());assert!(!ctrl.tx_ready());assert_eq!(ctrl.submit_packet(&[0x42;60]),Err(rings::Error::Completion));
    assert_eq!(with_device(|s|s.modern.as_ref().unwrap().notifications),count);assert!(ctrl.stop());drop(ctrl);
    with_device(|s|{assert_eq!(s.modern.as_ref().unwrap().addresses,[[0;6];2]);assert!(s.allocations.iter().all(|a|a.freed==a.words.len()*8/PAGE_SIZE));});
}
