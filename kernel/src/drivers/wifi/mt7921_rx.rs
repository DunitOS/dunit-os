//! Pre-firmware WM RX ring for MT7921 PCIe. No actual DMA/MMIO backend.
//! The fixed layout and ownership cursor share the TX adapter's lifetime.

use super::tx::{Layout as TxLayout, Span, TxIo};

pub(crate) const RX_BYTES: usize = 2048;
pub(crate) const RING_COUNT: u8 = 8;
const DMA_DONE: u32 = 1 << 31;
const LAST_SEC0: u32 = 1 << 30;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Layout { desc: u32, buf: u32 }

impl Layout {
    /// RX event ring index 0, distinct from the post-start MCU/data rings.
    pub(crate) fn new(tx: &TxLayout, desc_base: u64, buf_base: u64) -> Option<Self> {
        let d = Span::new(desc_base, 4096)?;
        let b = Span::new(buf_base, u64::from(RING_COUNT) * RX_BYTES as u64)?;
        if d.overlaps(b) || tx.overlaps(d) || tx.overlaps(b) { return None; }
        Some(Self { desc: desc_base as u32, buf: buf_base as u32 })
    }

    pub(crate) fn descriptor_base(&self) -> u32 { self.desc }
    pub(crate) fn buffer_base(&self) -> u32 { self.buf }

    fn descriptor(&self, index: u8) -> Posted {
        let address = self.buf + u32::from(index) * RX_BYTES as u32;
        let mut bytes=[0;16];
        bytes[..4].copy_from_slice(&address.to_le_bytes());
        // Uncompleted, capacity in SD_LEN0; no TX LAST_SEC0 bit.
        bytes[4..8].copy_from_slice(&((RX_BYTES as u32)<<16).to_le_bytes());
        Posted { index, address, descriptor_address:self.desc+u32::from(index)*16, bytes }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Posted {
    pub(crate) index: u8,
    pub(crate) address: u32,
    pub(crate) descriptor_address: u32,
    pub(crate) bytes: [u8; 16],
}

/// Same adapter as TX, not a second owner. Must keep RX pages inside its
/// device-wide allocation guard. No real implementation in this candidate.
pub(crate) trait BootIo: TxIo {
    /// Prepare reset/disabled RX event ring 0; read current indices.
    fn initialize_rx(&mut self, layout: &Layout) -> Result<(u32,u32),Self::Error>;
    /// Publish-ready descriptor and buffer; no doorbell during stage.
    fn stage_rx(&mut self, descriptor: &Posted) -> Result<(),Self::Error>;
    /// Device write barrier and producer-index publication.
    fn publish_rx(&mut self, producer: u8) -> Result<(),Self::Error>;
    /// Activate the verified boot DMA session after posting RX. The adapter
    /// must own any additional chip-required rings before enabling DMA.
    fn begin_boot_dma(&mut self) -> Result<(),Self::Error>;
    /// Read current descriptor with device-to-host synchronization once
    /// DDONE is observed. Must reject reset/stale-session observations.
    fn read_rx_desc(&mut self, index: u8) -> Result<[u8;16],Self::Error>;
    /// Copy the exact already completed bytes from the owned buffer. The
    /// descriptor's device-supplied pointer is never used for addressing.
    fn copy_rx(&mut self, index: u8, out: &mut [u8]) -> Result<(),Self::Error>;
    /// Consume one actual completed event from the separately owned
    /// post-firmware MCU RX ring 4. Never alias boot ring 0 pages or invent
    /// a capability/ack; no data RX is exposed through this interface.
    fn poll_alternate_mcu(&mut self,out:&mut[u8;RX_BYTES])->Result<Option<usize>,Self::Error>;
    /// Monotonic time for the bounded firmware-control phases.
    fn now_ms(&self) -> u64;
    /// Read MT_CONN_ON_MISC from the currently owned mapped device; never
    /// substitute a cached, synthetic, or guessed READY flag in production.
    fn conn_on_misc(&mut self) -> Result<u32,Self::Error>;
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Error<E> { Io(E), InitialIndex, Descriptor }

pub(crate) struct Ring {
    layout: Layout,
    producer: u8,
    consumer: u8,
}

impl Ring {
    pub(crate) fn new(layout: Layout) -> Self { Self { layout, producer:0, consumer:0 } }

    fn next(index: u8) -> u8 { (index+1)%RING_COUNT }

    pub(crate) fn initialize<B: BootIo>(&mut self, io: &mut B) -> Result<(),Error<B::Error>> {
        if io.initialize_rx(&self.layout).map_err(Error::Io)? != (0,0) {
            return Err(Error::InitialIndex);
        }
        // Keep one spare entry, as mt76_dma_rx_fill_buf does.
        for index in 0..RING_COUNT-1 {
            io.stage_rx(&self.layout.descriptor(index)).map_err(Error::Io)?;
        }
        self.producer=RING_COUNT-1;
        io.publish_rx(self.producer).map_err(Error::Io)
    }

    /// Consume at most one complete, single-descriptor boot message. All
    /// failures require poisoning the enclosing session (no partial refill
    /// retry). Fragments and dropped packets are not parsed as MCU replies.
    pub(crate) fn poll<B: BootIo>(&mut self, io: &mut B, out: &mut [u8;RX_BYTES])
        -> Result<Option<usize>,Error<B::Error>> {
        let index=self.consumer;
        let raw=io.read_rx_desc(index).map_err(Error::Io)?;
        let ctrl=u32::from_le_bytes(raw[4..8].try_into().unwrap());
        if ctrl&DMA_DONE==0 { return Ok(None); }
        let len=((ctrl>>16)&0x3fff) as usize;
        let expected=self.layout.descriptor(index);
        if raw[..4]!=expected.bytes[..4] || !(1..=RX_BYTES).contains(&len)
            || ctrl&LAST_SEC0==0 || ctrl&((1<<12)|(1<<14))!=0 {
            return Err(Error::Descriptor);
        }
        io.copy_rx(index,&mut out[..len]).map_err(Error::Io)?;
        self.consumer=Self::next(self.consumer);
        // Return only the spare slot, not the just-read buffer by pointer.
        // Bytes have been copied to CPU memory before the next publication.
        io.stage_rx(&self.layout.descriptor(self.producer)).map_err(Error::Io)?;
        self.producer=Self::next(self.producer);
        io.publish_rx(self.producer).map_err(Error::Io)?;
        Ok(Some(len))
    }
}
