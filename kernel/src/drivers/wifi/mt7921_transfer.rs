//! PCIe MT7921 ROM-patch / WM region preparation. Pure, allocation-free.
//! No descriptors, device ownership, DMA, MMIO or RF access. A prepared plan
//! is neither firmware authentication nor proof the device accepted any byte.

use super::{visit_patch, visit_wm, Error, MAX_REGIONS};
use core::num::NonZeroU32;

const NEED_RESPONSE: u32 = 1 << 31;
const PCI_SCATTER_MAX: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Region<'a> {
    address: u32,
    mode: u32,
    payload: &'a [u8],
}

pub(crate) struct Plan<'a> {
    regions: [Region<'a>; MAX_REGIONS],
    len: usize,
    /// Last downloadable WM override feature, if nonzero. Not a READY event.
    pub(crate) wm_override: Option<NonZeroU32>,
}

impl<'a> Plan<'a> {
    fn new() -> Self {
        Self { regions: [Region { address: 0, mode: 0, payload: &[] }; MAX_REGIONS],
               len: 0, wm_override: None }
    }

    fn push(&mut self, address: u32, mode: u32, payload: &'a [u8]) {
        // Only the private, count-bounded visitors can call this method.
        self.regions[self.len] = Region { address, mode, payload };
        self.len += 1;
    }

    pub(crate) fn patch(bytes: &'a [u8]) -> Result<Self, Error> {
        let mut plan = Self::new();
        visit_patch(bytes, |addr, key, data| {
            let mode = match key >> 24 {
                1 => 1 | (1 << 3) | ((key & 3) << 1),
                2 => 1 | (1 << 3) | (1 << 6),
                // Validator rejects all other values except plain and the
                // all-ones "not supported" sentinel, both plain transfers.
                _ => 0,
            };
            plan.push(addr, NEED_RESPONSE | mode, data);
        })?;
        Ok(plan)
    }

    pub(crate) fn wm(bytes: &'a [u8]) -> Result<Self, Error> {
        let mut plan = Self::new();
        visit_wm(bytes, |addr, features, data| {
            let mut mode = NEED_RESPONSE | u32::from(features & 6);
            if features & 1 != 0 { mode |= 1 | (1 << 3); }
            if features & (1 << 4) != 0 { mode |= 1 << 6; }
            if features & (1 << 5) != 0 {
                plan.wm_override = NonZeroU32::new(addr);
            }
            plan.push(addr, mode, data);
        })?;
        Ok(plan)
    }

    pub(crate) fn regions(&self) -> &[Region<'a>] { &self.regions[..self.len] }

    /// Read-only candidate counts, not a transfer or a completion.
    pub(crate) fn summary(&self)->(usize,usize,usize){
        let mut chunks=0;let mut init_patch=0;let mut encrypted=0;
        for r in self.regions(){
            chunks+=r.payload.len().div_ceil(PCI_SCATTER_MAX);
            if matches!(r.address,0x20_0000|0x90_0000){init_patch+=1;}
            if r.mode&1!=0{encrypted+=1;}
        }
        (chunks,init_patch,encrypted)
    }
}

/// WM-ring init command fields. seq is for the outer MCU TXD, not the body.
#[cfg(any(test, feature = "private-mt7921-native-adapter"))]
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Request {
    pub(crate) command: u8,
    pub(crate) sequence: u8,
    pub(crate) body: [u8; 12],
}

/// Prepared but not queued on the WM ring.
#[cfg(any(test, feature = "private-mt7921-native-adapter"))]
pub(crate) struct InitCommand<'a> {
    region: Region<'a>,
    sequence: u8,
}

#[cfg(any(test, feature = "private-mt7921-native-adapter"))]
impl<'a> Region<'a> {
    pub(crate) fn begin(self, sequence: u8) -> Option<InitCommand<'a>> {
        (1..=15).contains(&sequence).then_some(InitCommand { region: self, sequence })
    }
}

#[cfg(any(test, feature = "private-mt7921-native-adapter"))]
impl<'a> InitCommand<'a> {
    fn request(&self) -> Request {
        let r = self.region;
        let mut body = [0; 12];
        body[0..4].copy_from_slice(&r.address.to_le_bytes());
        body[4..8].copy_from_slice(&(r.payload.len() as u32).to_le_bytes());
        body[8..12].copy_from_slice(&r.mode.to_le_bytes());
        let command = match r.address { 0x20_0000 | 0x90_0000 => 0x05, _ => 0x01 };
        Request { command, sequence: self.sequence, body }
    }

    /// The callback accepts the command into the WM ring or enqueues nothing.
    /// No pending-response token exists until command admission succeeds.
    pub(crate) fn try_queue<E>(self, submit: impl FnOnce(Request) -> Result<(), E>)
        -> Result<PendingInit<'a>, (Self, E)> {
        if let Err(e) = submit(self.request()) { return Err((self, e)); }
        Ok(PendingInit { region: self.region, sequence: self.sequence })
    }
}

/// One queued init in an already serialized MCU session. The transport owns
/// that session and must reject stale or unrelated traffic before dispatch.
#[cfg(any(test, feature = "private-mt7921-native-adapter"))]
pub(crate) struct PendingInit<'a> {
    region: Region<'a>,
    sequence: u8,
}

#[cfg(any(test, feature = "private-mt7921-native-adapter"))]
impl<'a> PendingInit<'a> {
    /// Input is the sequence of a previously demultiplexed *solicited* MCU
    /// init response from this session, not a byte from an arbitrary RX frame.
    /// No unsolicited-event filtering or timeouts live here. Drop on reset or
    /// timeout; unrelated replies return the unchanged pending witness.
    pub(crate) fn on_init_response(self, sequence: u8) -> Result<Scatter<'a>, Self> {
        if sequence != self.sequence { return Err(self); }
        Ok(Scatter { remaining: self.region.payload })
    }
}

#[cfg(any(test, feature = "private-mt7921-native-adapter"))]
pub(crate) struct Scatter<'a> { remaining: &'a [u8] }

#[cfg(any(test, feature = "private-mt7921-native-adapter"))]
impl Scatter<'_> {
    /// Submit one raw FWDL-ring payload (no MCU TXD, no per-chunk MCU ACK).
    /// The callback must copy into queue-owned storage before returning Ok;
    /// Err means nothing was queued. Never retain a pointer to this slice
    /// for DMA. This cursor does not reclaim any descriptors or prove delivery.
    /// Ok(false) means the whole region is queued, *not* downloaded or READY.
    pub(crate) fn try_queue<E>(&mut self, submit: impl FnOnce(&[u8]) -> Result<(), E>) -> Result<bool, E> {
        if self.remaining.is_empty() { return Ok(false); }
        let (chunk, rest) = self.remaining.split_at(self.remaining.len().min(PCI_SCATTER_MAX));
        submit(chunk)?;
        self.remaining = rest;
        Ok(true)
    }
}
