//! RTL8852BE AX receive descriptor, firmware event and TX-report decoding.
//!
//! Linux v6.15 rtw89/pci.c, pci.h, core.c, core.h, txrx.h, fw.h, mac.h.
//! This narrow single-segment path is independent of 8852C/BE descriptors.
//! It accepts only CPU-owned copied buffers after the transport has checked
//! DMA completion and cache coherency. Parsing is not ownership, a firmware
//! acknowledgment is not link-up, and a scan report is not association.

pub(super) const BUFFER_BYTES: usize = 11454 + 40 + 4;
pub(super) const RING_ENTRIES: usize = 256;
const RXBD_BYTES: usize = 4;
const SHORT: usize = 16;
const LONG: usize = 32;
const WIFI: u8 = 0;
const RELEASE: u8 = 7;
const C2H: u8 = 10;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    Extent, DmaAddress, MultiSegment, ShiftUnsupported, PacketType,
    Integrity, WrongKind, EventLength, EventType, EventValue, Polluted,
    WrongCompletion, StaleCompletion, InvalidIndex,
}

fn u32_at(src: &[u8], at: usize) -> Result<u32, Error> {
    let v = src.get(at..at.checked_add(4).ok_or(Error::Extent)?)
        .ok_or(Error::Extent)?;
    Ok(u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
}

/// AX 8-byte RX buffer descriptor. Restrict to directly owned contiguous
/// buffer geometry below 4GiB; callers still must establish a coherent DMA
/// domain, allocate and publish a physical region before writing a ring.
pub(super) fn buffer_descriptor(dma: u64) -> Result<[u8; 8], Error> {
    if dma < 0x10_0000 || dma & 0xfff != 0 || dma.checked_add(BUFFER_BYTES as u64)
        .is_none_or(|end| end > 1u64 << 32)
    {
        return Err(Error::DmaAddress);
    }
    let mut out = [0; 8];
    out[..2].copy_from_slice(&(BUFFER_BYTES as u16).to_le_bytes());
    // Option high-DMA bits zero; no invented ownership flag.
    out[4..].copy_from_slice(&(dma as u32).to_le_bytes());
    Ok(out)
}

/// The two index fields are 12 bits; this specific ring has 256 entries.
/// No interpretation of reserved bits, stale host pointer or dead read.
/// In 8852BE the RX host/hardware indices equal means no available buffers.
/// Count is merely a snapshot; an owner must serialize consumption and
/// publish the new host pointer after returning buffers to device ownership.
pub(super) fn available(raw: u32, host: u16) -> Result<usize, Error> {
    if raw == 0xdead_beef || raw == u32::MAX || raw & 0xf000_f000 != 0
        || usize::from(host) >= RING_ENTRIES
    {
        return Err(Error::InvalidIndex);
    }
    let observed_host = (raw & 0xfff) as u16;
    let hardware = ((raw >> 16) & 0xfff) as usize;
    if observed_host != host || hardware >= RING_ENTRIES {
        return Err(Error::InvalidIndex);
    }
    Ok((hardware + RING_ENTRIES - usize::from(host)) % RING_ENTRIES)
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Rx<'a> {
    pub(super) tag: u16,
    pub(super) kind: u8,
    pub(super) long: bool,
    pub(super) rate: u16,
    pub(super) bandwidth: u8,
    pub(super) hardware_decrypted: bool,
    pub(super) software_decrypted: bool,
    pub(super) payload: &'a [u8],
    raw_management: bool,
}

impl<'a> Rx<'a> {
    /// No fragmented/multi-segment assembly: reject it rather than mixing
    /// stale segments. The upstream 8852BE sets check_rx_tag=false and
    /// rx_ring_eq_is_full=false. Tag is telemetry, not a proof of ownership.
    pub(super) fn parse(buf: &'a [u8]) -> Result<Self, Error> {
        if buf.len() > BUFFER_BYTES { return Err(Error::Extent); }
        let bd = u32_at(buf, 0)?;
        let written = (bd & 0x3fff) as usize;
        if bd & 0xc000 != 0xc000 { return Err(Error::MultiSegment); }
        let src = buf.get(..written).ok_or(Error::Extent)?;
        let d0 = u32_at(src, RXBD_BYTES)?;
        let d1 = u32_at(src, RXBD_BYTES + 4)?;
        let d3 = u32_at(src, RXBD_BYTES + 12)?;
        // AX query_rxdesc in this upstream revision does not initialize its
        // shift field from nonzero encoded shifts. Do not guess this layout.
        if d0 & 0xc000 != 0 { return Err(Error::ShiftUnsupported); }
        let long = d0 >> 31 != 0;
        let desc_bytes = if long { LONG } else { SHORT };
        let driver_info_bytes = ((d0 >> 28) & 7) as usize * 8;
        let offset = RXBD_BYTES + desc_bytes + driver_info_bytes;
        let pkt_bytes = (d0 & 0x3fff) as usize;
        if pkt_bytes == 0 { return Err(Error::Extent); }
        let end = offset.checked_add(pkt_bytes).ok_or(Error::Extent)?;
        let payload = src.get(offset..end).ok_or(Error::Extent)?;
        let kind = ((d0 >> 24) & 0xf) as u8;
        if !matches!(kind, WIFI | RELEASE | C2H) { return Err(Error::PacketType); }
        // Never forward a CRC/ICV-failed frame (including a purported event).
        if d3 & ((1 << 9) | (1 << 10)) != 0 { return Err(Error::Integrity); }
        let raw_management = if kind == WIFI && long {
            let d4 = u32_at(src, RXBD_BYTES + 16)?;
            let d7 = u32_at(src, RXBD_BYTES + 28)?;
            d4 & 3 == 0 && d7 & (1 << 21) == 0 && d3 & ((1 << 5) | (1 << 6)) == 0
        } else { false };
        Ok(Self {
            tag: ((bd >> 16) & 0x1fff) as u16, kind, long,
            rate: ((d1 >> 16) & 0x1ff) as u16,
            bandwidth: (d1 >> 30) as u8,
            hardware_decrypted: d3 & (1 << 2) != 0,
            software_decrypted: d3 & (1 << 1) != 0,
            payload, raw_management,
        })
    }

    /// Only unconverted, unencrypted management MPDUs can enter a future
    /// passive-scan/control-frame consumer. It must still validate 802.11
    /// addressing, BSSID, SSID, RSN, channel/regulatory and station state.
    /// No security claim is made from the mere descriptor hardware flags.
    pub(super) fn management(&self) -> Result<&'a [u8], Error> {
        if !self.raw_management || self.kind != WIFI || self.hardware_decrypted || self.software_decrypted
            || self.payload.len() < 24
        { return Err(Error::WrongKind); }
        let fc = u16::from_le_bytes([self.payload[0], self.payload[1]]);
        // Protocol version/type=0, no protected/ToDS/FromDS/fragments.
        // Only actual management frame bytes, not Ethernet or a CAM claim.
        if fc & 0x470f != 0 || self.payload[22] & 0x0f != 0 {
            return Err(Error::WrongKind);
        }
        Ok(self.payload)
    }

    pub(super) fn event(&self) -> Result<Event, Error> {
        if self.kind != C2H { return Err(Error::WrongKind); }
        Event::parse(self.payload)
    }

    /// Read one RPQ report. Parsing does not retire the corresponding WD or
    /// data-buffer DMA. Future owner must independently verify index and
    /// outstanding epoch/sequence/QSEL before using it. CH12 FWCMD never
    /// uses these RPQ reports; its multi-tag retirement is separate.
    pub(super) fn report(&self, n: usize) -> Result<TxReport, Error> {
        if self.kind != RELEASE || self.payload.len() % 4 != 0 {
            return Err(Error::WrongKind);
        }
        let dw = u32_at(self.payload, n.checked_mul(4).ok_or(Error::Extent)?)?;
        if dw >> 31 != 0 { return Err(Error::Polluted); }
        let sequence = ((dw >> 16) & 0x7fff) as u16;
        let status = ((dw >> 13) & 7) as u8;
        if sequence >= 512 || status > 3 { return Err(Error::EventValue); }
        Ok(TxReport { sequence, status, queue: ((dw >> 8) & 31) as u8, mac_id: dw as u8 })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct TxReport {
    pub(super) sequence: u16,
    pub(super) status: u8,
    pub(super) queue: u8,
    pub(super) mac_id: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Command {
    pub(super) category: u8,
    pub(super) class: u8,
    pub(super) function: u8,
    pub(super) sequence: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Event {
    Received(Command),
    Done { command: Command, status: u8 },
    Scan { channel: u8, reason: u8, status: u8, period: u8, tx_fail: u8, mac: u8 },
}

impl Event {
    fn parse(payload: &[u8]) -> Result<Self, Error> {
        let w0 = u32_at(payload, 0)?;
        let w1 = u32_at(payload, 4)?;
        // Exact complete C2H message length for this narrow dry run. No
        // partial messages, chain concatenation or bytes beyond RX extent.
        if (w1 & 0x3fff) as usize != payload.len() { return Err(Error::EventLength); }
        let category = w0 & 3;
        let class = (w0 >> 2) & 0x3f;
        let function = (w0 >> 8) & 0xff;
        match (category, class, function) {
            (1, 0, 0 | 1) => {
                if payload.len() != 12 { return Err(Error::EventLength); }
                let a = u32_at(payload, 8)?;
                let command = Command { category: (a & 3) as u8, class: ((a >> 2) & 0x3f) as u8,
                    function: ((a >> 8) & 0xff) as u8,
                    sequence: if function == 0 { (a >> 16) as u8 } else { (a >> 24) as u8 } };
                if function == 0 { Ok(Self::Received(command)) }
                else { Ok(Self::Done { command, status: (a >> 16) as u8 }) }
            }
            (1, 1, 9) => {
                // AX reports consume through w5 only. Never read BE-only
                // extensions. Refuse unknown extension lengths in this
                // profile; actual physical report still needs qualification.
                if payload.len() != 24 { return Err(Error::EventLength); }
                let a = u32_at(payload, 8)?;
                let b = u32_at(payload, 20)?;
                let reason = ((a >> 16) & 0xf) as u8;
                let status = ((a >> 20) & 0xf) as u8;
                if reason > 9 || status > 2 { return Err(Error::EventValue); }
                Ok(Self::Scan { channel: a as u8, reason, status, period: (a >> 24) as u8,
                    tx_fail: (b & 0xf) as u8, mac: ((b >> 26) & 1) as u8 })
            }
            _ => Err(Error::EventType),
        }
    }
}

/// Distinguish receive acknowledgment from command completion and reject
/// cross-session, stale, wrong-function or duplicate/unexpected completion.
/// C2H contains an 8-bit sequence only; owner must avoid sequence reuse
/// while an earlier firmware event may still be queued (reset/flush epoch).
#[derive(Debug)]
pub(super) struct PendingCommand {
    epoch: u64,
    command: Command,
    received: bool,
    completed: bool,
}

impl PendingCommand {
    pub(super) fn new(epoch: u64, command: Command) -> Result<Self, Error> {
        if epoch == 0 || command.category > 2 || command.class >= 64 {
            return Err(Error::WrongCompletion);
        }
        Ok(Self { epoch, command, received: false, completed: false })
    }

    pub(super) fn observe(&mut self, epoch: u64, event: Event) -> Result<Option<u8>, Error> {
        if self.epoch != epoch || self.completed { return Err(Error::StaleCompletion); }
        match event {
            Event::Received(command) if command == self.command && !self.received => {
                self.received = true;
                Ok(None)
            }
            Event::Done { command, status } if command == self.command => {
                self.completed = true;
                Ok(Some(status))
            }
            _ => Err(Error::WrongCompletion),
        }
    }
}
