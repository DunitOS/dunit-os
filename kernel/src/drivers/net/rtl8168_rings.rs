//! RTL8168H single-buffer descriptors and CPU-owned RX copies.
use super::{
    dma::DmaRegion,
    receive::RxQueue,
    rings::{Counters, Error},
};
use core::ptr::{addr_of_mut, copy_nonoverlapping, read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};
use dunit_packet_abi::{MAX_FRAME_LEN, MAX_RECORDS, MIN_FRAME_LEN};

const COUNT: usize = 32;
pub(super) const BUFFER_BYTES: usize = 2048;
const FCS_BYTES: usize = 4;
const TX_STALL_NS: u64 = 1_000_000_000;
const OWN: u32 = 1 << 31;
const END_RING: u32 = 1 << 30;
const WHOLE_FRAME: u32 = (1 << 29) | (1 << 28);
const RX_LENGTH: u32 = 0x3fff;
const RX_ERRORS: u32 = (1 << 22) | (1 << 21) | (1 << 20) | (1 << 19);
const TX_ERRORS: u32 = (1 << 25) | (1 << 23); // underrun, error summary

#[repr(C)]
struct Descriptor {
    options: u32,
    options2: u32,
    address: u64,
}

const RX_RING: usize = 0;
const TX_RING: usize = COUNT * core::mem::size_of::<Descriptor>();
const RX_BUFFERS: usize = 2 * TX_RING;
const TX_BUFFERS: usize = RX_BUFFERS + COUNT * BUFFER_BYTES;
const DMA_BYTES: usize = TX_BUFFERS + COUNT * BUFFER_BYTES;
const _: () = {
    assert!(core::mem::size_of::<Descriptor>() == 16);
    assert!(TX_RING % 256 == 0);
    assert!(BUFFER_BYTES <= 0x1fff);
};

pub(super) struct Rings {
    dma: DmaRegion,
    received: RxQueue,
    rx_head: usize,
    tx_head: usize,
    tx_pending: usize,
    tx_stall_since: Option<u64>,
    pub(super) counters: Counters,
    pub(super) tx_errors: u64,
}

impl Rings {
    pub(super) fn allocate() -> Option<Self> {
        let rings = Self {
            // Use the 32-bit DMA mode for the first profile.
            dma: DmaRegion::allocate_below(DMA_BYTES, 1 << 32)?,
            received: RxQueue::allocate(MAX_RECORDS)?,
            rx_head: 0,
            tx_head: 0,
            tx_pending: 0,
            tx_stall_since: None,
            counters: Counters::default(),
            tx_errors: 0,
        };
        for slot in 0..COUNT {
            let end = Self::end(slot);
            unsafe {
                write_volatile(
                    rings.desc(RX_RING, slot),
                    Descriptor {
                        options: (OWN | end | BUFFER_BYTES as u32).to_le(),
                        options2: 0,
                        address: rings.physical(RX_BUFFERS + slot * BUFFER_BYTES).to_le(),
                    },
                );
                write_volatile(
                    rings.desc(TX_RING, slot),
                    Descriptor {
                        options: end.to_le(),
                        options2: 0,
                        address: rings.physical(TX_BUFFERS + slot * BUFFER_BYTES).to_le(),
                    },
                );
            }
        }
        Some(rings)
    }

    fn physical(&self, offset: usize) -> u64 {
        (self.dma.physical() + offset) as u64
    }

    fn desc(&self, ring: usize, slot: usize) -> *mut Descriptor {
        let start = (self.dma.virtual_address() + ring) as *mut Descriptor;
        unsafe { start.add(slot) }
    }

    fn end(slot: usize) -> u32 {
        if slot == COUNT - 1 {
            END_RING
        } else {
            0
        }
    }

    pub(super) fn rx_physical(&self) -> u64 {
        self.physical(RX_RING)
    }

    pub(super) fn tx_physical(&self) -> u64 {
        self.physical(TX_RING)
    }

    pub(super) fn publish(&mut self) {
        self.dma.publish();
    }

    /// The controller must have verified reset and PCI DMA quiescence.
    pub(super) unsafe fn retire_after_reset(&mut self) {
        self.dma.retire_after_reset();
    }

    pub(super) fn tx_ready(&self) -> bool {
        self.tx_pending < COUNT
    }

    pub(super) fn tx_pending(&self) -> bool {
        self.tx_pending != 0
    }

    pub(super) fn submit(&mut self, frame: &[u8]) -> Result<(), Error> {
        if !(MIN_FRAME_LEN..=MAX_FRAME_LEN).contains(&frame.len()) {
            return Err(Error::InvalidLength);
        }
        if !self.tx_ready() {
            self.counters.tx_full += 1;
            return Err(Error::Full);
        }
        let slot = (self.tx_head + self.tx_pending) % COUNT;
        let desc = self.desc(TX_RING, slot);
        let buffer = (self.dma.virtual_address() + TX_BUFFERS + slot * BUFFER_BYTES) as *mut u8;
        unsafe {
            copy_nonoverlapping(frame.as_ptr(), buffer, frame.len());
            write_volatile(addr_of_mut!((*desc).options2), 0);
            fence(Ordering::Release);
            let options = OWN | Self::end(slot) | WHOLE_FRAME | frame.len() as u32;
            write_volatile(addr_of_mut!((*desc).options), options.to_le());
        }
        self.tx_pending += 1;
        self.counters.tx_packets += 1;
        self.counters.tx_bytes += frame.len() as u64;
        Ok(())
    }

    /// Returns false if a link-up queue has stopped making progress.
    pub(super) fn reap_tx(&mut self, now: u64, link_up: bool) -> bool {
        let pending_before = self.tx_pending;
        while self.tx_pending() {
            let desc = self.desc(TX_RING, self.tx_head);
            let options = u32::from_le(unsafe { read_volatile(addr_of_mut!((*desc).options)) });
            if options & OWN != 0 {
                break;
            }
            fence(Ordering::Acquire);
            self.tx_errors += u64::from(options & TX_ERRORS != 0);
            self.counters.tx_completed += 1;
            self.tx_pending -= 1;
            self.tx_head = (self.tx_head + 1) % COUNT;
        }
        if !link_up || !self.tx_pending() || self.tx_pending != pending_before {
            self.tx_stall_since = None;
        }
        if link_up && self.tx_pending() {
            let since = *self.tx_stall_since.get_or_insert(now);
            if now.saturating_sub(since) >= TX_STALL_NS {
                return false;
            }
        }
        true
    }

    pub(super) fn drain_rx(&mut self) {
        for _ in 0..COUNT {
            let slot = self.rx_head;
            let desc = self.desc(RX_RING, slot);
            let options = u32::from_le(unsafe { read_volatile(addr_of_mut!((*desc).options)) });
            if options & OWN != 0 {
                break;
            }
            fence(Ordering::Acquire);
            let length = ((options & RX_LENGTH) as usize).saturating_sub(FCS_BYTES);
            let valid = options & (WHOLE_FRAME | RX_ERRORS) == WHOLE_FRAME
                && (MIN_FRAME_LEN..=MAX_FRAME_LEN).contains(&length);
            let copied = if let Some(output) = self.received.next_buffer().filter(|_| valid) {
                let buffer =
                    (self.dma.virtual_address() + RX_BUFFERS + slot * BUFFER_BYTES) as *const u8;
                unsafe { copy_nonoverlapping(buffer, output.as_mut_ptr(), length) };
                self.received.commit(length);
                self.counters.rx_packets += 1;
                self.counters.rx_bytes += length as u64;
                true
            } else {
                false
            };
            self.counters.rx_dropped += u64::from(!copied);
            unsafe {
                write_volatile(addr_of_mut!((*desc).options2), 0);
                fence(Ordering::Release);
                let options = OWN | Self::end(slot) | BUFFER_BYTES as u32;
                write_volatile(addr_of_mut!((*desc).options), options.to_le());
            }
            self.rx_head = (slot + 1) % COUNT;
        }
    }

    pub(super) fn rx_frame(&self, index: usize) -> Option<&[u8]> {
        self.received.get(index)
    }

    pub(super) fn consume_rx(&mut self, count: usize) {
        self.received.consume(count);
    }
}
