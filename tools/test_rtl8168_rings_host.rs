//! Exercise RTL8168H descriptors against simulated 32-bit DMA memory.

#[path = "../kernel/src/drivers/dma.rs"]
mod dma;
#[path = "../kernel/src/drivers/net/receive.rs"]
mod receive;
#[allow(dead_code)]
#[path = "../kernel/src/drivers/net/rings.rs"]
mod rings;
#[path = "../kernel/src/drivers/net/rtl8168_rings.rs"]
mod rtl8168_rings;

use dunit_packet_abi::{MAX_FRAME_LEN, MIN_FRAME_LEN};
use rtl8168_rings::Rings;
use std::cell::RefCell;
use std::ptr::{copy_nonoverlapping, read_volatile, write_volatile};

const PAGE_BYTES: usize = 4096;
const DMA_LIMIT: usize = 1 << 32;
const COUNT: usize = 32;
const BUFFER_BYTES: usize = 2048;
const OWN: u32 = 1 << 31;
const EOR: u32 = 1 << 30;
const FIRST: u32 = 1 << 29;
const WHOLE: u32 = FIRST | (1 << 28);
const RX_CRC_ERROR: u32 = 1 << 19;
const TX_ERROR: u32 = 1 << 23;
const FCS: [u8; 4] = [0xde, 0xad, 0xbe, 0xef];

struct Allocation {
    physical: usize,
    words: Box<[u64]>,
    freed: Vec<bool>,
}

impl Allocation {
    fn contains(&self, physical: usize) -> bool {
        (self.physical..self.physical + self.words.len() * 8).contains(&physical)
    }
}

thread_local! {
    static MEMORY: RefCell<Vec<Allocation>> = const { RefCell::new(Vec::new()) };
}

mod memory {
    pub mod pmm {
        use crate::{Allocation, DMA_LIMIT, MEMORY, PAGE_BYTES};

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
                MEMORY.with_borrow_mut(|allocations| {
                    let bytes = pages * PAGE_BYTES;
                    let physical = if limit <= DMA_LIMIT {
                        limit.checked_sub(bytes)?
                    } else {
                        DMA_LIMIT + allocations.len() * 0x100000
                    };
                    assert!(physical + bytes <= limit);
                    assert!(allocations.iter().all(|entry| !entry.contains(physical)));
                    allocations.push(Allocation {
                        physical,
                        words: vec![0; bytes / 8].into_boxed_slice(),
                        freed: vec![false; pages],
                    });
                    Some(PhysicalAddress(physical))
                })
            }

            pub fn free_frame(&self, page: PhysicalAddress) {
                MEMORY.with_borrow_mut(|allocations| {
                    let allocation = allocations.iter_mut().find(|a| a.contains(page.0)).unwrap();
                    let offset = page.0 - allocation.physical;
                    assert_eq!(offset % PAGE_BYTES, 0);
                    let freed = &mut allocation.freed[offset / PAGE_BYTES];
                    assert!(!*freed, "duplicate free of {:#x}", page.0);
                    *freed = true;
                });
            }
        }
    }

    pub mod vmm {
        use crate::MEMORY;

        pub fn phys_to_virt(physical: usize) -> usize {
            MEMORY.with_borrow_mut(|allocations| {
                let entry = allocations
                    .iter_mut()
                    .find(|a| a.contains(physical))
                    .unwrap();
                entry.words.as_mut_ptr() as usize + (physical - entry.physical)
            })
        }
    }
}

#[repr(C)]
struct Descriptor {
    options: u32,
    options2: u32,
    address: u64,
}

impl Descriptor {
    fn pointer(ring: u64, slot: usize) -> *mut Self {
        assert!(slot < COUNT);
        let base = memory::vmm::phys_to_virt(ring as usize) as *mut Self;
        unsafe { base.add(slot) }
    }

    fn read(ring: u64, slot: usize) -> Self {
        let raw = unsafe { read_volatile(Self::pointer(ring, slot)) };
        Self {
            options: u32::from_le(raw.options),
            options2: u32::from_le(raw.options2),
            address: u64::from_le(raw.address),
        }
    }
}

fn new_rings() -> Rings {
    MEMORY.with_borrow_mut(Vec::clear);
    Rings::allocate().unwrap()
}

fn end(slot: usize) -> u32 {
    if slot == COUNT - 1 {
        EOR
    } else {
        0
    }
}

fn complete(ring: u64, slot: usize, options: u32) {
    let desc = Descriptor::read(ring, slot);
    assert_ne!(desc.options & OWN, 0);
    unsafe {
        write_volatile(
            Descriptor::pointer(ring, slot),
            Descriptor {
                options: (options | (desc.options & EOR)).to_le(),
                options2: 0x1234u32.to_le(),
                address: desc.address.to_le(),
            },
        );
    }
}

fn receive(ring: u64, slot: usize, frame: &[u8]) {
    let desc = Descriptor::read(ring, slot);
    assert_ne!(desc.options & OWN, 0);
    let buffer = memory::vmm::phys_to_virt(desc.address as usize) as *mut u8;
    let wire_len = frame.len() + FCS.len();
    assert!(wire_len <= BUFFER_BYTES);
    unsafe {
        copy_nonoverlapping(frame.as_ptr(), buffer, frame.len());
        copy_nonoverlapping(FCS.as_ptr(), buffer.add(frame.len()), FCS.len());
    }
    complete(ring, slot, WHOLE | wire_len as u32);
}

#[test]
fn descriptor_rings_and_buffers_fit_below_four_gibibytes() {
    let rings = new_rings();
    let rx = rings.rx_physical() as usize;
    let tx = rings.tx_physical() as usize;
    let ring_bytes = COUNT * 16;
    let buffer_bytes = COUNT * BUFFER_BYTES;
    assert_eq!(rx % PAGE_BYTES, 0);
    assert_eq!(tx % 256, 0);
    assert_eq!(tx, rx + ring_bytes);
    assert_eq!(
        (rx + 2 * ring_bytes + 2 * buffer_bytes).next_multiple_of(PAGE_BYTES),
        DMA_LIMIT
    );

    for slot in 0..COUNT {
        let rx_desc = Descriptor::read(rx as u64, slot);
        let tx_desc = Descriptor::read(tx as u64, slot);
        let rx_buffer = rx + 2 * ring_bytes + slot * BUFFER_BYTES;
        assert_eq!(rx_desc.address, rx_buffer as u64);
        assert_eq!(tx_desc.address, (rx_buffer + buffer_bytes) as u64);
        assert!(tx_desc.address + BUFFER_BYTES as u64 <= DMA_LIMIT as u64);
        assert_eq!(rx_desc.options, OWN | end(slot) | BUFFER_BYTES as u32);
        assert_eq!(tx_desc.options, end(slot));
        assert_eq!(rx_desc.options2 | tx_desc.options2, 0);
    }
}

#[test]
fn tx_reaps_in_order_and_reuses_slots_after_wrap() {
    let mut rings = new_rings();
    let tx = rings.tx_physical();
    for slot in 0..COUNT {
        let frame = [slot as u8; MIN_FRAME_LEN];
        rings.submit(&frame).unwrap();
        let desc = Descriptor::read(tx, slot);
        assert_eq!(desc.options, OWN | WHOLE | end(slot) | MIN_FRAME_LEN as u32);
        let buffer = memory::vmm::phys_to_virt(desc.address as usize) as *const u8;
        assert_eq!(
            unsafe { std::slice::from_raw_parts(buffer, frame.len()) },
            &frame
        );
    }
    assert!(!rings.tx_ready());
    assert_eq!(
        rings.submit(&[0xff; MIN_FRAME_LEN]),
        Err(rings::Error::Full)
    );

    for slot in 1..COUNT {
        complete(tx, slot, if slot == COUNT - 1 { TX_ERROR } else { 0 });
    }
    assert!(rings.reap_tx(0, true));
    assert_eq!(rings.counters.tx_completed, 0);
    assert!(!rings.tx_ready());

    complete(tx, 0, 0);
    assert!(rings.reap_tx(1, true));
    assert_eq!(rings.counters.tx_completed, COUNT as u64);
    assert_eq!(rings.tx_errors, 1);
    assert!(!rings.tx_pending());
    rings.submit(&[0xff; MAX_FRAME_LEN]).unwrap();
    let first = Descriptor::read(tx, 0);
    assert_eq!(first.options, OWN | WHOLE | MAX_FRAME_LEN as u32);
    assert_eq!(first.options2, 0);
    assert_eq!(Descriptor::read(tx, COUNT - 1).options, EOR | TX_ERROR);
}

#[test]
fn rx_strips_fcs_and_recycles_a_full_ring_with_a_bounded_backlog() {
    let mut rings = new_rings();
    let rx = rings.rx_physical();
    for slot in 0..COUNT {
        receive(rx, slot, &[slot as u8; MIN_FRAME_LEN]);
    }
    rings.drain_rx();
    for slot in 0..COUNT {
        assert_eq!(
            rings.rx_frame(slot),
            Some([slot as u8; MIN_FRAME_LEN].as_slice())
        );
        let desc = Descriptor::read(rx, slot);
        assert_eq!(desc.options, OWN | end(slot) | BUFFER_BYTES as u32);
        assert_eq!(desc.options2, 0);
    }
    assert_eq!(rings.rx_frame(COUNT), None);

    receive(rx, 0, &[0xfe; MIN_FRAME_LEN]);
    rings.drain_rx();
    assert_eq!(rings.counters.rx_dropped, 1);
    assert_eq!(rings.rx_frame(0), Some([0; MIN_FRAME_LEN].as_slice()));
    assert_eq!(Descriptor::read(rx, 0).options, OWN | BUFFER_BYTES as u32);

    rings.consume_rx(1);
    let frame = [0xff; MAX_FRAME_LEN];
    receive(rx, 1, &frame);
    rings.drain_rx();
    assert_eq!(rings.rx_frame(0), Some([1; MIN_FRAME_LEN].as_slice()));
    assert_eq!(rings.rx_frame(COUNT - 1), Some(frame.as_slice()));
    assert_eq!(rings.counters.rx_packets, COUNT as u64 + 1);
    assert_eq!(
        rings.counters.rx_bytes,
        (COUNT * MIN_FRAME_LEN + MAX_FRAME_LEN) as u64
    );
}

#[test]
fn rx_recycles_fragments_errors_and_out_of_range_lengths() {
    let mut rings = new_rings();
    let rx = rings.rx_physical();
    let normal_length = (MIN_FRAME_LEN + FCS.len()) as u32;
    let invalid = [
        FIRST | normal_length,
        WHOLE | RX_CRC_ERROR | normal_length,
        WHOLE | (FCS.len() as u32 - 1),
        WHOLE | (normal_length - 1),
        WHOLE | (MAX_FRAME_LEN + FCS.len() + 1) as u32,
    ];
    for (slot, status) in invalid.into_iter().enumerate() {
        complete(rx, slot, status);
    }
    let frame = [0x33; MIN_FRAME_LEN];
    receive(rx, invalid.len(), &frame);
    rings.drain_rx();
    assert_eq!(rings.counters.rx_dropped, invalid.len() as u64);
    assert_eq!(rings.rx_frame(0), Some(frame.as_slice()));
    assert_eq!(rings.rx_frame(1), None);
    for slot in 0..=invalid.len() {
        let desc = Descriptor::read(rx, slot);
        assert_eq!(desc.options, OWN | BUFFER_BYTES as u32);
        assert_eq!(desc.options2, 0);
    }
}

#[test]
fn tx_stall_timer_restarts_after_link_loss_and_progress() {
    let mut rings = new_rings();
    let frame = [0x5a; MIN_FRAME_LEN];
    rings.submit(&frame).unwrap();
    rings.submit(&frame).unwrap();
    let second = 1_000_000_000;

    assert!(rings.reap_tx(0, true));
    assert!(rings.reap_tx(second - 1, true));
    assert!(rings.reap_tx(second, false));
    assert!(rings.reap_tx(10 * second, false));
    assert!(rings.reap_tx(10 * second, true));
    assert!(rings.reap_tx(11 * second - 1, true));
    complete(rings.tx_physical(), 0, 0);
    assert!(rings.reap_tx(11 * second, true));
    assert_eq!(rings.counters.tx_completed, 1);
    assert!(rings.reap_tx(12 * second - 1, true));
    assert!(!rings.reap_tx(12 * second, true));
}

#[test]
fn published_dma_requires_retirement_before_reclaim() {
    for (published, retired) in [(false, false), (true, false), (true, true)] {
        let mut rings = new_rings();
        if published {
            rings.publish();
        }
        if retired {
            // The simulated NIC has ceased DMA before acknowledging reset.
            unsafe { rings.retire_after_reset() };
        }
        drop(rings);
        MEMORY.with_borrow(|allocations| {
            let [dma, copied] = allocations.as_slice() else {
                panic!("expected DMA and copied RX allocations");
            };
            assert!(dma.physical < DMA_LIMIT);
            assert!(copied.physical >= DMA_LIMIT);
            let reclaim_dma = !published || retired;
            assert!(dma.freed.iter().all(|&page| page == reclaim_dma));
            assert!(copied.freed.iter().all(|&page| page));
        });
    }
}
