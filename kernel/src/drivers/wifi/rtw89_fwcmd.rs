//! RTL8852BE AX FWCMD CH12 descriptor and resource ownership model.
//! CPU-only preparation; no DMA/MMIO writes, allocation, or activation.
//!
//! Linux v6.15 rtw89/pci.c, pci.h, rtw8852be.c, rtw8852b.c, core.c,
//! core.h, txrx.h, reg.h, mac.h. Critically, consumed H2C descriptors
//! are NOT immediately retired DMA buffers: the reference driver retains
//! RTW89_PCI_MULTITAG (8) consumed buffers before reclaim.

use super::rtw89_firmware::Catalogue;
use super::rtw89_fwdl::{self, Packet, PacketKind, Phase, Stager, TransportFacts, CHUNK_BYTES};
use super::rtw89_resource::Candidate;

pub(super) const RING_ENTRIES: usize = 256;
pub(super) const TXBD_BYTES: usize = 8;
pub(super) const TXWD_BYTES: usize = 24;
pub(super) const FRAME_BYTES: usize = TXWD_BYTES + CHUNK_BYTES;
pub(super) const QUARANTINE: usize = 8;
pub(super) const SLOTS: usize = QUARANTINE + 2;
const PAGE: u64 = 4096;
const BAR_MIN_BYTES: u64 = 0x2000; // CH12 AX index/base/BDRAM geometry only.
const DEAD: u32 = 0xdead_beef;
const SYS_CFG1: usize = 0xf0;
const STOP_MASK: u32 = (0x1f << 16) | (0xf << 8);
const BUSY_MASK: u32 = 0x7fff << 8;
const HCI_OR_BDRAM_RESET: u32 = (1 << 13) | (1 << 11) | (1 << 3);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    Aperture,
    DmaFrame,
    Overlap,
    Identity,
    CutUnavailable,
    Firmware(rtw89_fwdl::Error),
    Faulted,
    Pending,
    NoPending,
    NoBuffer,
    PacketLength,
    WrongReceipt,
    NotPublished,
    InvalidIndex,
    UnexpectedIndex,
    StopUnproven,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Layout {
    candidate: Candidate,
    pub(super) extent: u64,
    pub(super) ring_dma: u32,
    pub(super) packets_dma: [u32; SLOTS],
}

impl Layout {
    /// Validate geometry of an independently owned, already measured BAR
    /// and independently allocated coherent DMA frames. Does not discover
    /// an extent, acquire ownership, allocate, map or authorize bus master.
    pub(super) fn validate(candidate: Candidate, extent: u64, ring: u64,
        packets: [u64; SLOTS]) -> Result<Self, Error> {
        let bar = candidate.bar2.base;
        let bar_end = bar.checked_add(extent).ok_or(Error::Aperture)?;
        let limit = if candidate.bar2.wide { 1u64 << 52 } else { 1u64 << 32 };
        if extent < BAR_MIN_BYTES || !extent.is_power_of_two()
            || bar < 0x10_0000 || bar & (extent - 1) != 0 || bar_end > limit
        {
            return Err(Error::Aperture);
        }
        let check_frame = |base: u64| -> Result<u32, Error> {
            let end = base.checked_add(PAGE).ok_or(Error::DmaFrame)?;
            // This limited native profile never relies on DAC high address
            // handling. Every full contiguous frame must fit below 4 GiB.
            if base < 0x10_0000 || base & (PAGE - 1) != 0 || end > 1u64 << 32 {
                return Err(Error::DmaFrame);
            }
            if base < bar_end && bar < end {
                return Err(Error::Overlap);
            }
            Ok(base as u32)
        };
        let ring_dma = check_frame(ring)?;
        let mut packets_dma = [0; SLOTS];
        for (i, &address) in packets.iter().enumerate() {
            let physical = check_frame(address)?;
            if physical == ring_dma || packets_dma[..i].contains(&physical) {
                return Err(Error::Overlap);
            }
            packets_dma[i] = physical;
        }
        Ok(Self { candidate, extent, ring_dma, packets_dma })
    }

    /// The caller must own and map this validated BAR before supplying the
    /// observation callback. No native caller exists yet. The cut is a
    /// stable SYS_CFG1 observation, not the PCI revision byte.
    pub(super) fn observe_chip_cut(&self, mut read_owned: impl FnMut(usize) -> Option<u32>)
        -> Result<CutWitness, Error> {
        if SYS_CFG1 as u64 + 4 > self.extent {
            return Err(Error::Aperture);
        }
        let value = read_owned(SYS_CFG1).ok_or(Error::CutUnavailable)?;
        if matches!(value, 0 | u32::MAX | DEAD) || read_owned(SYS_CFG1) != Some(value) {
            return Err(Error::CutUnavailable);
        }
        Ok(CutWitness {
            bar: self.candidate.bar2.base,
            extent: self.extent,
            cut: ((value >> 12) & 0xf) as u8,
        })
    }
}

/// A stable cut observation from the independently mapped aperture.
#[derive(Clone, Copy, Debug)]
pub(super) struct CutWitness {
    bar: u64,
    extent: u64,
    cut: u8,
}

impl CutWitness {
    pub(super) fn cut(&self) -> u8 { self.cut }
}

/// Readback captured only by a real PCI owner after a verified reset/stop.
/// This candidate consumes observations but does not perform those actions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct StopSample {
    pub(super) command: u16,
    pub(super) init_cfg1: u32,
    pub(super) dma_stop1: u32,
    pub(super) dma_busy1: u32,
}

/// A status sample is insufficient by itself. Require two stable observations
/// and independent proof of a completed reset/retirement for this epoch.
#[derive(Debug)]
pub(super) struct Quiescence {
    epoch: u64,
}

impl Quiescence {
    pub(super) fn validate(epoch: u64, reset_retired: bool, a: StopSample, b: StopSample)
        -> Result<Self, Error> {
        if epoch == 0 || !reset_retired || a != b || a.command == u16::MAX
            || a.command & (1 << 2) != 0
            || [a.init_cfg1, a.dma_stop1, a.dma_busy1].iter()
                .any(|&v| matches!(v, u32::MAX | DEAD))
            || a.init_cfg1 & HCI_OR_BDRAM_RESET != 0
            || a.dma_stop1 & STOP_MASK != STOP_MASK
            || a.dma_busy1 & BUSY_MASK != 0
        {
            return Err(Error::StopUnproven);
        }
        Ok(Self { epoch })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Receipt {
    pub(super) packet: Packet,
    pub(super) slot: usize,
    pub(super) descriptor_index: u16,
    pub(super) next_host_index: u16,
}

#[derive(Debug)]
pub(super) struct Prepared {
    pub(super) receipt: Receipt,
    pub(super) dma_address: u32,
    pub(super) descriptor: [u8; TXBD_BYTES],
    pub(super) frame: [u8; FRAME_BYTES],
    pub(super) frame_len: usize,
}

#[derive(Clone, Copy, Debug)]
struct Pending {
    receipt: Receipt,
    published: bool,
}

#[derive(Debug)]
pub(super) struct Adapter<'a> {
    stage: Stager<'a>,
    layout: Layout,
    epoch: u64,
    host: u16,
    hardware: u16,
    pending: Option<Pending>,
    occupied: [bool; SLOTS],
    quarantine: [usize; QUARANTINE],
    q_head: usize,
    q_len: usize,
    failed: bool,
    stopped: bool,
}

fn index(raw: u32) -> Result<(u16, u16), Error> {
    // AX TXBD_IDX: host bits 11:0, hardware bits 27:16.
    if raw == DEAD || raw == u32::MAX || raw & 0xf000_f000 != 0 {
        return Err(Error::InvalidIndex);
    }
    let host = (raw & 0xfff) as u16;
    let hardware = ((raw >> 16) & 0xfff) as u16;
    if usize::from(host) >= RING_ENTRIES || usize::from(hardware) >= RING_ENTRIES {
        return Err(Error::InvalidIndex);
    }
    Ok((host, hardware))
}

impl<'a> Adapter<'a> {
    /// Admission is host-testable only. Native owner must independently
    /// establish actual ownership, authenticated bytes, security and cut.
    /// The initial ring must have been reset and both indices read back zero.
    pub(super) fn new(catalogue: &Catalogue<'a>, facts: TransportFacts, layout: Layout,
        cut: CutWitness, initial_index: u32) -> Result<Self, Error> {
        let c = layout.candidate;
        if (facts.vendor, facts.device, facts.class, facts.header_type)
            != (c.vendor, c.device, c.class, c.header_type)
        {
            return Err(Error::Identity);
        }
        if cut.bar != c.bar2.base || cut.extent != layout.extent
            || facts.observed_cut != Some(cut.cut)
        {
            return Err(Error::CutUnavailable);
        }
        if index(initial_index)? != (0, 0) {
            return Err(Error::UnexpectedIndex);
        }
        let stage = Stager::admit(catalogue, facts).map_err(Error::Firmware)?;
        Ok(Self {
            stage, layout, epoch: facts.epoch, host: 0, hardware: 0,
            pending: None, occupied: [false; SLOTS], quarantine: [0; QUARANTINE],
            q_head: 0, q_len: 0, failed: false, stopped: false,
        })
    }

    pub(super) fn phase(&self) -> Phase { self.stage.phase() }
    pub(super) fn retained_slots(&self) -> usize {
        self.occupied.iter().filter(|&&b| b).count()
    }
    pub(super) fn can_release_arena(&self) -> bool { self.stopped }
    pub(super) fn ring_dma(&self) -> u32 { self.layout.ring_dma }

    pub(super) fn observe_control(&mut self, value: u8) -> Result<(), Error> {
        if self.failed || self.stopped { return Err(Error::Faulted); }
        if self.pending.is_some() { return Err(Error::Pending); }
        match self.stage.observe_control(value) {
            Ok(()) => Ok(()),
            Err(error) => {
                if self.stage.phase() == Phase::Fault { self.failed = true; }
                Err(Error::Firmware(error))
            }
        }
    }

    /// Produce a CPU-only frame and descriptor. A future native owner copies
    /// them into exactly the referenced coherent slots; no device write is
    /// performed here. The reservation stays owned until completion/stop.
    pub(super) fn prepare(&mut self) -> Result<Prepared, Error> {
        if self.failed || self.stopped { return Err(Error::Faulted); }
        if self.pending.is_some() || self.stage.has_outstanding() { return Err(Error::Pending); }
        let slot = self.occupied.iter().position(|&b| !b).ok_or(Error::NoBuffer)?;
        // This scratch is NEVER submitted for DMA. Stager's logical token
        // tracks this CPU packet; actual device-buffer ownership is separate.
        let mut scratch = [0u8; CHUNK_BYTES];
        let packet = self.stage.stage(&mut scratch).map_err(Error::Firmware)?;
        if !(24..=CHUNK_BYTES).contains(&packet.length) {
            // The upstream AX software-sequence field reads payload offsets
            // 22..24. Restrict this profile to the pinned images' lengths.
            self.stage.abort();
            let _ = self.stage.retire(packet, false);
            self.failed = true;
            return Err(Error::PacketLength);
        }
        let mut frame = [0u8; FRAME_BYTES];
        // RTL8852B firmware command: legacy 24-byte WD BODY only, CH12,
        // FW_DL bit for raw section payloads (not the H2C header command).
        let dword0 = (12u32 << 16)
            | if matches!(packet.kind, PacketKind::Section { .. }) { 1 << 20 } else { 0 };
        frame[..4].copy_from_slice(&dword0.to_le_bytes());
        frame[8..12].copy_from_slice(&(packet.length as u32).to_le_bytes());
        let seq = u32::from(u16::from_le_bytes([scratch[22], scratch[23]]) >> 4);
        frame[12..16].copy_from_slice(&seq.to_le_bytes());
        let frame_len = TXWD_BYTES + packet.length;
        frame[TXWD_BYTES..frame_len].copy_from_slice(&scratch[..packet.length]);

        let dma_address = self.layout.packets_dma[slot];
        let mut descriptor = [0u8; TXBD_BYTES];
        descriptor[..2].copy_from_slice(&(frame_len as u16).to_le_bytes());
        descriptor[2..4].copy_from_slice(&(1u16 << 14).to_le_bytes()); // LS; DMA_HI=0.
        descriptor[4..8].copy_from_slice(&dma_address.to_le_bytes());
        let next_host_index = (usize::from(self.host) + 1) % RING_ENTRIES;
        let receipt = Receipt {
            packet, slot, descriptor_index: self.host, next_host_index: next_host_index as u16,
        };
        self.occupied[slot] = true;
        self.pending = Some(Pending { receipt, published: false });
        Ok(Prepared { receipt, dma_address, descriptor, frame, frame_len })
    }

    /// Called only after owner actually published the descriptor and doorbell,
    /// using genuine index readback. The model performs no publication itself.
    pub(super) fn confirm_publication(&mut self, receipt: Receipt, raw: u32) -> Result<(), Error> {
        if self.failed || self.stopped { return Err(Error::Faulted); }
        let pending = self.pending.ok_or(Error::NoPending)?;
        if pending.receipt != receipt || pending.published {
            return Err(Error::WrongReceipt);
        }
        // Any publication uncertainty retains reservation until verified stop.
        self.pending = Some(Pending { receipt, published: true });
        self.host = receipt.next_host_index;
        self.observe_index(raw)
    }

    /// A valid one-descriptor HW index advance consumes a packet, but
    /// it does not retire the actual DMA frame. Keep the last eight consumed
    /// frames quarantined exactly as upstream's H2C release queue does.
    pub(super) fn observe_index(&mut self, raw: u32) -> Result<(), Error> {
        if self.failed || self.stopped { return Err(Error::Faulted); }
        let pending = self.pending.ok_or(Error::NoPending)?;
        if !pending.published { return Err(Error::NotPublished); }
        let (host, hardware) = match index(raw) {
            Ok(v) => v,
            Err(error) => { self.abort(); return Err(error); }
        };
        if host != self.host || (hardware != self.hardware && hardware != self.host) {
            self.abort();
            return Err(Error::UnexpectedIndex);
        }
        if hardware == self.hardware { return Ok(()); }

        self.hardware = hardware;
        self.pending = None;
        if self.q_len == QUARANTINE {
            let old = self.quarantine[self.q_head];
            self.occupied[old] = false;
            self.q_head = (self.q_head + 1) % QUARANTINE;
            self.q_len -= 1;
        }
        let tail = (self.q_head + self.q_len) % QUARANTINE;
        self.quarantine[tail] = pending.receipt.slot;
        self.q_len += 1;

        // Only the logical CPU-only staging reservation is returned here.
        // Its independent DMA frame stays occupied in the quarantine.
        if let Err(error) = self.stage.retire(pending.receipt.packet, true) {
            self.abort();
            return Err(Error::Firmware(error));
        }
        Ok(())
    }

    /// Fault/timeout cannot release actual outstanding or quarantined frames.
    pub(super) fn abort(&mut self) {
        self.failed = true;
        self.stage.abort();
    }

    /// Release-all requires proven independent reset/retirement and stable
    /// stopped observations for the same epoch. No optimistic cleanup.
    pub(super) fn retire_after_stop(&mut self, proof: Quiescence) -> Result<(), Error> {
        if proof.epoch != self.epoch || self.stopped {
            return Err(Error::StopUnproven);
        }
        self.abort();
        if let Some(pending) = self.pending.take() {
            let _ = self.stage.retire(pending.receipt.packet, false);
        }
        self.occupied.fill(false);
        self.q_len = 0;
        self.stopped = true;
        Ok(())
    }
}
