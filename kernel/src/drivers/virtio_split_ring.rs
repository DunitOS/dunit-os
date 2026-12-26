//! Shared little-endian split virtqueue layout and coherent-memory protocol.
//! OASIS VirtIO 1.2 §2.7. Existing x86 legacy queues require a 4 KiB
//! alignment of the used area; modern transports may use the same padding.
//! EVENT_IDX storage is reserved but the feature is not negotiated here.
//! No MMIO, BAR probing, DMA mapping, descriptor-buffer ownership, cache
//! maintenance or feature negotiation is performed by this module.
use core::{
    ptr::{read_volatile, write_volatile},
    sync::atomic::{fence, Ordering},
};

pub(crate) const DESC_BYTES: usize = 16;
const USED_BYTES: usize = 8;
const ALIGNMENT: usize = 4096;
const MAX_SIZE: usize = 32768;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    QueueFull,
    InvalidHead,
    InvalidIndex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    size: usize,
    avail: usize,
    used: usize,
    bytes: usize,
}
impl Layout {
    pub fn new(size: usize) -> Option<Self> {
        if size == 0 || size > MAX_SIZE || !size.is_power_of_two() {
            return None;
        }
        let avail = size.checked_mul(DESC_BYTES)?;
        let avail_end = avail.checked_add(6)?.checked_add(size.checked_mul(2)?)?;
        let used = avail_end.checked_next_multiple_of(ALIGNMENT)?;
        let bytes = used
            .checked_add(6)?
            .checked_add(size.checked_mul(USED_BYTES)?)?;
        Some(Self {
            size,
            avail,
            used,
            bytes,
        })
    }
    pub fn size(self) -> usize {
        self.size
    }
    pub fn avail(self) -> usize {
        self.avail
    }
    pub fn used(self) -> usize {
        self.used
    }
    pub fn bytes(self) -> usize {
        self.bytes
    }

    /// The caller still owns memory, lifetime, physical alignment and DMA
    /// coherency. Validate the CPU-accessible extent before ring arithmetic.
    /// A legacy device needs a 4 KiB-aligned physical base; modern descriptors
    /// need 16-byte physical alignment. Here virtual addresses are used only
    /// for the volatile u16/u32 accesses (no physical addressing).
    pub fn memory(self, base: usize, len: usize) -> Option<Memory> {
        if base == 0 || base % 8 != 0 || len < self.bytes {
            return None;
        }
        base.checked_add(len)?;
        Some(Memory { base, layout: self })
    }
    fn slot(self, index: u16) -> usize {
        usize::from(index) % self.size
    }

    /// Modulo-u16 producer progress, with the caller's outstanding-descriptor
    /// ownership bound. Do not consume a stale or fabricated completion.
    pub fn pending(self, observed: u16, previous: u16, in_flight: usize) -> Result<usize, Error> {
        let ready = usize::from(observed.wrapping_sub(previous));
        if in_flight > self.size || ready > in_flight {
            Err(Error::InvalidIndex)
        } else {
            Ok(ready)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Used {
    pub id: u32,
    pub length: u32,
}

/// This is only a checked address extent, not an owning DMA object. All
/// accesses remain unsafe: caller must guarantee live coherent RAM at this
/// address and serialize driver-side access. Device must be unable to mutate
/// descriptor/available memory; platform-specific non-coherent DMA requires
/// cache synchronization and suitable device-domain barriers before use.
#[derive(Clone, Copy)]
pub(crate) struct Memory {
    base: usize,
    layout: Layout,
}
impl Memory {
    /// Publish one already-initialized descriptor chain. Neither the head
    /// nor avail index is changed on validation failure.
    ///
    /// Safety: owned, coherent, live writable ring; descriptors initialized;
    /// no concurrent driver writer; caller owns 'head' and both local indexes.
    pub unsafe fn publish(self, producer: &mut u16, consumer: u16, head: u16) -> Result<(), Error> {
        if usize::from(head) >= self.layout.size {
            return Err(Error::InvalidHead);
        }
        let outstanding = self.layout.pending(*producer, consumer, self.layout.size)?;
        if outstanding == self.layout.size {
            return Err(Error::QueueFull);
        }
        let avail = self.base + self.layout.avail;
        let slot = self.layout.slot(*producer);
        write_volatile((avail + 4 + 2 * slot) as *mut u16, head.to_le());
        let next = producer.wrapping_add(1);
        // All descriptor, buffer and ring-element stores precede avail.idx.
        fence(Ordering::Release);
        write_volatile((avail + 2) as *mut u16, next.to_le());
        *producer = next;
        Ok(())
    }

    /// Safety: live coherent ring; no other driver consumer.
    pub unsafe fn used_index(self) -> u16 {
        u16::from_le(read_volatile(
            (self.base + self.layout.used + 2) as *const u16,
        ))
    }

    /// Read at most one completion using the device's actual used.idx. The
    /// caller commits the local consumer index only after driver-specific
    /// ownership and length checks (including duplicate-head detection).
    ///
    /// Safety: live coherent ring, exclusive driver consumer, valid local
    /// ownership state. This is not a cache-maintenance primitive.
    pub unsafe fn completion(self, consumer: u16, in_flight: usize) -> Result<Option<Used>, Error> {
        let observed = self.used_index();
        if self.layout.pending(observed, consumer, in_flight)? == 0 {
            return Ok(None);
        }
        // Device's used.idx publication precedes reading its element/data.
        fence(Ordering::Acquire);
        let entry = self.base + self.layout.used + 4 + USED_BYTES * self.layout.slot(consumer);
        let id = u32::from_le(read_volatile(entry as *const u32));
        if id as usize >= self.layout.size {
            return Err(Error::InvalidHead);
        }
        let length = u32::from_le(read_volatile((entry + 4) as *const u32));
        Ok(Some(Used { id, length }))
    }
}

/// Full store/notification order for the existing coherent x86 transport.
/// ARM CPU-memory qualification does not certify external DMA coherency.
pub(crate) fn before_notify() {
    fence(Ordering::SeqCst);
}
