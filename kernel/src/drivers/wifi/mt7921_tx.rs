//! MT7921 PCIe firmware-only TX queue candidate.
//! Pure queue accounting and adapter contract: no hardware backend, RF,
//! MMIO, DMA allocation or device registration here.

const SLOT_BYTES: usize = 4096;
const DESC_BYTES: u64 = 16;
const DMA_LIMIT: u64 = 1 << 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Queue {
    Firmware,
    Wm,
}

impl Queue {
    pub(crate) fn ring_id(self) -> u8 {
        match self { Self::Firmware => 16, Self::Wm => 17 }
    }

    pub(crate) fn descriptors(self) -> u16 {
        match self { Self::Firmware => 128, Self::Wm => 256 }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Span {
    start: u64,
    end: u64,
}

impl Span {
    pub(super) fn new(start: u64, size: u64) -> Option<Self> {
        // Conservative allocator contract: page-aligned, nonzero, wholly below
        // 4 GiB. Never truncate a high address into a 32-bit descriptor.
        let end = start.checked_add(size)?;
        (start != 0 && start % SLOT_BYTES as u64 == 0 && end <= DMA_LIMIT)
            .then_some(Self { start, end })
    }

    pub(super) fn overlaps(self, other: Self) -> bool {
        self.start < other.end && other.start < self.end
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RingLayout {
    pub(crate) queue: Queue,
    descriptors: Span,
    buffers: Span,
}

impl RingLayout {
    pub(crate) fn descriptor_base(&self) -> u32 { self.descriptors.start as u32 }
    pub(crate) fn buffer_base(&self) -> u32 { self.buffers.start as u32 }

    fn new(queue: Queue, desc_base: u64, buf_base: u64) -> Option<Self> {
        let n = u64::from(queue.descriptors());
        // Reserve whole pages even for the 2048-byte FWDL descriptor array.
        let descriptors = Span::new(desc_base, (n * DESC_BYTES).next_multiple_of(SLOT_BYTES as u64))?;
        let buffers = Span::new(buf_base, n * SLOT_BYTES as u64)?;
        (!descriptors.overlaps(buffers)).then_some(Self { queue, descriptors, buffers })
    }

    fn frame(self, index: u16, len: usize) -> Frame {
        // Only submit() can call this: index < ring count, 1..=4096 bytes.
        let buffer = self.buffer_base() + u32::from(index) * SLOT_BYTES as u32;
        // Exact single-buffer mt76_desc: LE buf0, ctrl, buf1, info.
        // LAST_SEC0 set; DMA_DONE clear. No second segment or high address.
        let mut descriptor = [0; 16];
        descriptor[..4].copy_from_slice(&buffer.to_le_bytes());
        descriptor[4..8].copy_from_slice(&(((len as u32) << 16) | (1 << 30)).to_le_bytes());
        Frame { queue: self.queue, index, buffer, descriptor,
                descriptor_address: self.descriptor_base() + u32::from(index) * DESC_BYTES as u32 }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Layout {
    fw: RingLayout,
    wm: RingLayout,
}

impl Layout {
    /// A future allocator must still establish genuine device DMA mappings.
    /// This checks the arithmetic and disjointness of all four reserved spans.
    pub(crate) fn new(fw_desc: u64, fw_buf: u64, wm_desc: u64, wm_buf: u64) -> Option<Self> {
        let fw = RingLayout::new(Queue::Firmware, fw_desc, fw_buf)?;
        let wm = RingLayout::new(Queue::Wm, wm_desc, wm_buf)?;
        for a in [fw.descriptors, fw.buffers] {
            for b in [wm.descriptors, wm.buffers] {
                if a.overlaps(b) { return None; }
            }
        }
        Some(Self { fw, wm })
    }

    pub(crate) fn ring(&self, queue: Queue) -> &RingLayout {
        match queue { Queue::Firmware => &self.fw, Queue::Wm => &self.wm }
    }

    pub(super) fn overlaps(&self, span: Span) -> bool {
        [self.fw.descriptors,self.fw.buffers,self.wm.descriptors,self.wm.buffers]
            .iter().any(|other| other.overlaps(span))
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Frame {
    pub(crate) queue: Queue,
    pub(crate) index: u16,
    pub(crate) buffer: u32,
    pub(crate) descriptor_address: u32,
    pub(crate) descriptor: [u8; 16],
}

/// Future adapter, usable only after exclusive device ownership and genuine
/// allocator setup. No implementation here accesses physical hardware.
/// The backend must own its allocations; no external resource releaser may
/// outlive this session. Transport deliberately forgets an unretired backend
/// rather than run its destructor. The real adapter still owns the physical
/// claim, each DMA allocation, and the actual stop/transaction-drain proof.
pub(crate) trait TxIo {
    type Error;

    /// Verify the freshly programmed disabled/reset ring, including layout,
    /// initialize all unused descriptors to DMA_DONE, and read current
    /// CPU_IDX/DMA_IDX. Return Err if the current owner/session or config is
    /// uncertain. Neither call may start DMA.
    fn initialize(&mut self, ring: &RingLayout) -> Result<(u32, u32), Self::Error>;

    /// Stage a payload copy into its exclusively owned slot, then descriptor.
    /// No doorbell or DMA publication, even on Err. This also applies if a
    /// partial CPU-side copy fails. The borrowed input is never mapped for DMA.
    fn stage(&mut self, frame: &Frame, data: &[u8]) -> Result<(), Self::Error>;

    /// Publication on the fully initialized owned device (including RX), after
    /// a real DMA write barrier and producer-index update.
    /// Err can mean an ambiguous doorbell. The caller must quarantine, not
    /// retry or free that slot.
    fn publish(&mut self, queue: Queue, producer: u16) -> Result<(), Self::Error>;

    /// Fresh DMA_IDX (not MCU response or cached interrupt), synchronizing
    /// device writes before any reuse. Old-session/reset observations are
    /// errors at this boundary, as they cannot be identified by index alone.
    fn consumed(&mut self, queue: Queue) -> Result<u32, Self::Error>;

    /// Device-wide stop, bounded timeout, verify both WFDMA directions idle
    /// and ownership/PCI transaction drain before returning Ok. An Err must
    /// retain DMA allocations. Do not equate empty TX queues with safe release.
    fn stop_and_verify(&mut self) -> Result<(), Self::Error>;
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Error<E> {
    InitialState,
    Initialization(E),
    Length,
    Backpressure,
    Quarantined,
    Stopped,
    Stage(E),
    UncertainPublication(E),
    Consumer(E),
    InvalidConsumer,
    Stop(E),
}

#[derive(Debug, Eq, PartialEq)]
struct Cursor {
    producer: u16,
    consumer: u16,
}

impl Cursor {
    fn distance(start: u16, end: u16, count: u16) -> u16 {
        if end >= start { end - start } else { count - start + end }
    }

    fn occupied(&self, count: u16) -> u16 { Self::distance(self.consumer, self.producer, count) }

    fn next(index: u16, count: u16) -> u16 {
        if index + 1 == count { 0 } else { index + 1 }
    }
}

#[derive(Debug, Eq, PartialEq)]
enum State { Fresh, Running, Quarantined, Retired }

/// One serialized owner of two independent TX ring producer/consumer indices.
/// A fresh backend has no allocations exposed to DMA yet.
/// The backend is bound to this session by value; callers cannot substitute
/// another adapter when polling or retiring the queue.
/// The session must not be re-used after any ambiguous publication/observation.
pub(crate) struct Transport<B: TxIo> {
    io: Option<B>,
    layout: Layout,
    fw: Cursor,
    wm: Cursor,
    state: State,
}

impl<B: TxIo> Transport<B> {
    pub(crate) fn new(layout: Layout, io: B) -> Self {
        Self { io: Some(io), layout, fw: Cursor { producer: 0, consumer: 0 },
               wm: Cursor { producer: 0, consumer: 0 }, state: State::Fresh }
    }

    pub(crate) fn initialize(&mut self) -> Result<(), Error<B::Error>> {
        if self.state != State::Fresh { return Err(Error::InitialState); }
        // Even a partial initialization must retain the backend.
        self.state = State::Quarantined;
        for queue in [Queue::Firmware, Queue::Wm] {
            let ring = *self.layout.ring(queue);
            match self.backend().initialize(&ring) {
                Ok((0, 0)) => {},
                Ok(_) => return Err(Error::InitialState),
                Err(e) => return Err(Error::Initialization(e)),
            }
        }
        self.state = State::Running;
        Ok(())
    }

    pub(super) fn backend(&mut self) -> &mut B {
        // The adapter is taken only by into_retired(), which consumes self.
        self.io.as_mut().expect("owned TX adapter")
    }

    pub(super) fn quarantine(&mut self) {
        if self.state != State::Retired { self.state = State::Quarantined; }
    }

    fn running<E>(&self) -> Result<(), Error<E>> {
        match self.state {
            State::Running => Ok(()),
            State::Quarantined => Err(Error::Quarantined),
            State::Fresh | State::Retired => Err(Error::Stopped),
        }
    }

    fn cursor(&self, queue: Queue) -> &Cursor {
        match queue { Queue::Firmware => &self.fw, Queue::Wm => &self.wm }
    }

    fn cursor_mut(&mut self, queue: Queue) -> &mut Cursor {
        match queue { Queue::Firmware => &mut self.fw, Queue::Wm => &mut self.wm }
    }

    pub(crate) fn occupied(&self, queue: Queue) -> u16 {
        self.cursor(queue).occupied(queue.descriptors())
    }

    /// Raw FWDL data, or a separately prepared complete WM command frame.
    /// A Stage/Backpressure result admits nothing; UncertainPublication must
    /// abort the firmware cursor and quarantine the whole device.
    pub(crate) fn submit(&mut self, queue: Queue, data: &[u8]) -> Result<(), Error<B::Error>> {
        self.running()?;
        if data.is_empty() || data.len() > SLOT_BYTES { return Err(Error::Length); }
        let count = queue.descriptors();
        // Upstream raw-ring admission: queued + 1 < ndesc - 1.
        if self.occupied(queue) >= count - 2 { return Err(Error::Backpressure); }
        let head = self.cursor(queue).producer;
        let frame = self.layout.ring(queue).frame(head, data.len());
        self.backend().stage(&frame, data).map_err(Error::Stage)?;
        let next = Cursor::next(head, count);
        // An ambiguous error is treated as possibly published.
        self.cursor_mut(queue).producer = next;
        if let Err(e) = self.backend().publish(queue, next) {
            self.state = State::Quarantined;
            return Err(Error::UncertainPublication(e));
        }
        Ok(())
    }

    /// The observed consumer can advance only across the current in-flight
    /// span. This gate prevents arbitrary indices, wrap errors and over-reuse;
    /// successful TX reclaim is not an MCU acknowledgement or firmware READY.
    pub(crate) fn reclaim(&mut self, queue: Queue) -> Result<u16, Error<B::Error>> {
        self.running()?;
        let observed = match self.backend().consumed(queue) {
            Ok(value) => value,
            Err(e) => {
                self.state = State::Quarantined;
                return Err(Error::Consumer(e));
            }
        };
        let count = queue.descriptors();
        let cursor = self.cursor(queue);
        let advance = if observed < u32::from(count) {
            Cursor::distance(cursor.consumer, observed as u16, count)
        } else {
            count
        };
        if advance > cursor.occupied(count) {
            self.state = State::Quarantined;
            return Err(Error::InvalidConsumer);
        }
        self.cursor_mut(queue).consumer = observed as u16;
        Ok(advance)
    }

    /// No slot/ring release on an ambiguous stop. The caller may retry only
    /// the device-level stop; it may never submit again from this session.
    pub(crate) fn retire(&mut self) -> Result<(), Error<B::Error>> {
        if self.state == State::Retired { return Err(Error::Stopped); }
        self.state = State::Quarantined;
        self.backend().stop_and_verify().map_err(Error::Stop)?;
        self.state = State::Retired;
        Ok(())
    }

    /// Report arithmetic/layout ownership only after the external stop proof.
    /// Does not free physical memory or stand in for the adapter's guard.
    pub(crate) fn into_retired(mut self) -> Result<(Layout, B), Self> {
        if self.state == State::Retired {
            Ok((self.layout, self.io.take().expect("owned TX adapter")))
        } else { Err(self) }
    }
}

impl<B: TxIo> Drop for Transport<B> {
    fn drop(&mut self) {
        if matches!(self.state, State::Running | State::Quarantined) {
            // Fail-safe abandonment: running the adapter's destructor could
            // free memory still visible to DMA. Retain the device claim and
            // allocations. Real integration must report this bounded leak and
            // stop probing the device until an explicit reset recovery.
            core::mem::forget(self.io.take());
        }
    }
}

#[cfg(test)]
#[path = "mt7921_tx_tests.rs"]
pub(crate) mod tests;
