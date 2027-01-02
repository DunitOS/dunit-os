//! Host-testable RTL8852BE V0 firmware staging, using the existing MFW
//! catalogue reader. This module owns only byte geometry and packet order.
//! It never acquires PCI ownership, changes security, submits DMA, nor
//! enables a radio. Native observations must come from the transport owner.
//!
//! Layout and wire sequence: Linux v6.15 rtw89/fw.h and fw.c
//! (rtw89_fw_hdr_parser_v0, __rtw89_fw_download_hdr/main), mac.c (AX
//! path/readiness checks), and reg.h (WCPU_FW_CTRL). Secure-boot-enabled
//! devices are deliberately unsupported by this limited staging path.

use super::rtw89_firmware::{Catalogue, Entry, NORMAL, NORMAL_CE};

const FIXED_HEADER: usize = 32;
const SECTION_HEADER: usize = 16;
const MAX_SECTIONS: usize = 10;
const CHECKSUM_BYTES: usize = 8;
const SECURITY_SECTION: u8 = 9;
const SIGNATURE_BYTES: usize = 512;
const H2C_HEADER: usize = 8;
pub(super) const CHUNK_BYTES: usize = 2020;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    ImageType,
    HeaderTruncated,
    HeaderVersion,
    SectionCount,
    SectionTableTruncated,
    DynamicLength,
    UnsupportedSection,
    EmptySection,
    SectionExtent,
    FormattedMsscUnsupported,
    MissingOrDuplicateSecuritySection,
    TrailingBytes,
    WrongDevice,
    CutUnknown,
    NoMatchingImage,
    TransportUnverified,
    FirmwareUnverified,
    SecurityUnknown,
    SecureBootUnsupported,
    InvalidEpoch,
    WrongPhase,
    BufferTooSmall,
    PacketOutstanding,
    WrongCompletion,
    InvalidControl,
    FirmwareChecksum,
    FirmwareSecurity,
    FirmwareCut,
    FirmwareReserved,
    TransportFailed,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Section<'a> {
    pub(super) kind: u8,
    pub(super) download_addr: u32,
    pub(super) image_offset: usize,
    pub(super) declared_bytes: usize,
    pub(super) checksum: bool,
    pub(super) redownload: bool,
    pub(super) data: &'a [u8],
    pub(super) mssc_count: u32,
}

#[derive(Debug)]
pub(super) struct Image<'a> {
    bytes: &'a [u8],
    base_header: usize,
    data_start: usize,
    sections: [Option<Section<'a>>; MAX_SECTIONS],
    count: usize,
    pub(super) version: [u8; 4],
    pub(super) commit: u32,
    pub(super) idmem_share_mode: u8,
}

fn word(bytes: &[u8], offset: usize) -> Result<u32, Error> {
    let end = offset.checked_add(4).ok_or(Error::SectionExtent)?;
    let v = bytes.get(offset..end).ok_or(Error::HeaderTruncated)?;
    Ok(u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
}

impl<'a> Image<'a> {
    /// Structural inspection of a non-MP normal/CE record. This does not
    /// establish provenance, security mode, or a suitable physical cut.
    pub(super) fn inspect(entry: Entry<'a>) -> Result<Self, Error> {
        if entry.mp != 0 || !matches!(entry.kind, NORMAL | NORMAL_CE) {
            return Err(Error::ImageType);
        }
        let bytes = entry.bytes;
        if bytes.len() < FIXED_HEADER {
            return Err(Error::HeaderTruncated);
        }
        let w3 = word(bytes, 12)?;
        if w3 >> 24 != 0 {
            return Err(Error::HeaderVersion);
        }
        let count = ((word(bytes, 24)? >> 8) & 0xff) as usize;
        if !(1..=MAX_SECTIONS).contains(&count) {
            return Err(Error::SectionCount);
        }
        let base_header = FIXED_HEADER + count * SECTION_HEADER;
        if bytes.len() < base_header {
            return Err(Error::SectionTableTruncated);
        }
        let w7 = word(bytes, 28)?;
        let data_start = if w7 & (1 << 16) != 0 {
            // Dynamic metadata is host-side, not part of the H2C header.
            let full = ((w3 >> 16) & 0xff) as usize;
            let dyn_len = full.checked_sub(base_header).ok_or(Error::DynamicLength)?;
            if dyn_len < 8 || full > bytes.len()
                || word(bytes, base_header)? as usize != dyn_len
            {
                return Err(Error::DynamicLength);
            }
            full
        } else {
            base_header
        };

        let mut sections = [None; MAX_SECTIONS];
        let mut offset = data_start;
        let mut security_sections = 0;
        for (i, dst) in sections[..count].iter_mut().enumerate() {
            let at = FIXED_HEADER + i * SECTION_HEADER;
            let w1 = word(bytes, at + 4)?;
            let kind = ((w1 >> 24) & 0xf) as u8;
            // Deliberately limited to the known RTL8852B V0 section types.
            if !matches!(kind, 1 | 2 | SECURITY_SECTION) {
                return Err(Error::UnsupportedSection);
            }
            let declared_bytes = (w1 & 0xff_ffff) as usize;
            if declared_bytes == 0 {
                return Err(Error::EmptySection);
            }
            let checksum = w1 & (1 << 28) != 0;
            let data_len = declared_bytes + if checksum { CHECKSUM_BYTES } else { 0 };
            let data_end = offset.checked_add(data_len).ok_or(Error::SectionExtent)?;
            let data = bytes.get(offset..data_end).ok_or(Error::SectionExtent)?;

            // An unformatted MSSC pool follows the security payload, but is
            // not part of the payload extent. V0 has no DSP checksum flag.
            let mssc_count = if kind == SECURITY_SECTION {
                security_sections += 1;
                let n = word(bytes, at + 8)?;
                if n & 0xff == 0xff {
                    return Err(Error::FormattedMsscUnsupported);
                }
                n
            } else {
                0
            };
            let mssc_len = usize::try_from(mssc_count).ok()
                .and_then(|n| n.checked_mul(SIGNATURE_BYTES))
                .ok_or(Error::SectionExtent)?;
            let next = data_end.checked_add(mssc_len).ok_or(Error::SectionExtent)?;
            if next > bytes.len() {
                return Err(Error::SectionExtent);
            }
            *dst = Some(Section {
                kind,
                download_addr: word(bytes, at)? & 0x1fff_ffff,
                image_offset: offset,
                declared_bytes,
                checksum,
                redownload: w1 & (1 << 29) != 0,
                data,
                mssc_count,
            });
            offset = next;
        }
        if security_sections != 1 {
            return Err(Error::MissingOrDuplicateSecuritySection);
        }
        if offset != bytes.len() {
            return Err(Error::TrailingBytes);
        }
        Ok(Self {
            bytes, base_header, data_start, sections, count,
            version: word(bytes, 4)?.to_le_bytes(),
            commit: word(bytes, 8)?,
            idmem_share_mode: ((w7 >> 18) & 0xf) as u8,
        })
    }

    pub(super) fn count(&self) -> usize { self.count }
    pub(super) fn section(&self, index: usize) -> Option<Section<'a>> {
        self.sections.get(index).copied().flatten()
    }

    /// Base without dynamic host metadata, dynamic length, raw payload bytes
    /// (including checksum tails), nominal section chunks and MSSC count.
    /// These are geometry only, not authorized or submitted packets.
    pub(super) fn summary(&self) -> (usize, usize, usize, usize, u32) {
        let (mut payload, mut chunks, mut mssc) = (0, 0, 0);
        for section in self.sections[..self.count].iter().flatten() {
            payload += section.data.len();
            chunks += section.data.len().div_ceil(CHUNK_BYTES);
            mssc += section.mssc_count;
        }
        (self.base_header, self.data_start - self.base_header, payload, chunks, mssc)
    }
}

/// Facts from the native owner, not inferred from PCI revision or file parsing.
/// A true flag requires independent proof by that owner. This candidate
/// provides no native constructor/sensing path; only host fixtures can exercise
/// it until the device transport and firmware provenance checks exist.
#[derive(Clone, Copy, Debug)]
pub(super) struct TransportFacts {
    pub(super) vendor: u16,
    pub(super) device: u16,
    pub(super) class: u16,
    pub(super) header_type: u8,
    pub(super) observed_cut: Option<u8>,
    pub(super) owned_bar2_and_transport: bool,
    pub(super) source_verified: bool,
    pub(super) security: Option<SecurityMode>,
    pub(super) epoch: u64,
    pub(super) h2c_sequence: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SecurityMode {
    NotEnabledByDevice,
    EnabledByDevice,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Phase {
    AwaitH2cPath,
    Header,
    AwaitFwdlPath,
    Data,
    AwaitFirmwareInit,
    FirmwareInitObserved,
    Fault,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PacketKind {
    Header,
    Section { index: usize, offset: usize },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Packet {
    pub(super) epoch: u64,
    pub(super) ordinal: u32,
    pub(super) kind: PacketKind,
    pub(super) length: usize,
}

/// One outstanding staged packet at any time. The future DMA owner MUST
/// retain its actual packet buffer until retirement is proven; this records
/// the sequencing obligation, it does not own/copy hardware descriptors.
#[derive(Debug)]
pub(super) struct Stager<'a> {
    image: Image<'a>,
    epoch: u64,
    h2c_sequence: u8,
    phase: Phase,
    section: usize,
    offset: usize,
    ordinal: u32,
    outstanding: Option<Packet>,
}

impl<'a> Stager<'a> {
    pub(super) fn admit(catalogue: &Catalogue<'a>, facts: TransportFacts) -> Result<Self, Error> {
        if facts.vendor != 0x10ec || !matches!(facts.device, 0xb852 | 0xb85b)
            || facts.class != 0x0280 || facts.header_type & 0x7f != 0
        {
            return Err(Error::WrongDevice);
        }
        if !facts.owned_bar2_and_transport {
            return Err(Error::TransportUnverified);
        }
        if !facts.source_verified {
            return Err(Error::FirmwareUnverified);
        }
        let cut = facts.observed_cut.filter(|&c| c < 16).ok_or(Error::CutUnknown)?;
        // Never reinterpret an unknown or enabled secure-boot configuration.
        match facts.security {
            None => return Err(Error::SecurityUnknown),
            Some(SecurityMode::EnabledByDevice) => return Err(Error::SecureBootUnsupported),
            Some(SecurityMode::NotEnabledByDevice) => {}
        }
        if facts.epoch == 0 {
            return Err(Error::InvalidEpoch);
        }
        let entry = catalogue.select_normal(Some(cut)).ok_or(Error::NoMatchingImage)?;
        let image = Image::inspect(entry)?;
        Ok(Self {
            image, epoch: facts.epoch, h2c_sequence: facts.h2c_sequence,
            phase: Phase::AwaitH2cPath, section: 0, offset: 0, ordinal: 0,
            outstanding: None,
        })
    }

    pub(super) fn phase(&self) -> Phase { self.phase }
    pub(super) fn has_outstanding(&self) -> bool { self.outstanding.is_some() }

    /// Observe AX WCPU_FW_CTRL from the transport while awaiting a path or
    /// final firmware status. An FF/dead device read cannot signal success.
    /// FirmwareInitObserved means only a status bit was observed after all
    /// packet retirements, never link/authentication or managed radio ready.
    pub(super) fn observe_control(&mut self, control: u8) -> Result<(), Error> {
        if !matches!(self.phase, Phase::AwaitH2cPath | Phase::AwaitFwdlPath | Phase::AwaitFirmwareInit) {
            return Err(Error::WrongPhase);
        }
        if control == 0xff {
            self.abort();
            return Err(Error::InvalidControl);
        }
        let status = control >> 5;
        let fault = match status {
            2 => Some(Error::FirmwareChecksum),
            3 => Some(Error::FirmwareSecurity),
            4 => Some(Error::FirmwareCut),
            5 => Some(Error::FirmwareReserved),
            _ => None,
        };
        if let Some(error) = fault {
            self.abort();
            return Err(error);
        }
        match self.phase {
            Phase::AwaitH2cPath | Phase::AwaitFwdlPath if status == 7 => {
                // A stale pre-download INIT observation is not new readiness.
                self.abort();
                Err(Error::InvalidControl)
            }
            Phase::AwaitH2cPath if control & (1 << 1) != 0 => {
                self.phase = Phase::Header;
                Ok(())
            }
            Phase::AwaitFwdlPath if control & (1 << 2) != 0 => {
                self.phase = Phase::Data;
                Ok(())
            }
            Phase::AwaitFirmwareInit if status == 7 => {
                self.phase = Phase::FirmwareInitObserved;
                Ok(())
            }
            _ => Ok(()), // Not ready; caller must use a bounded timeout.
        }
    }

    /// Stage only into a transport-owned CPU buffer, never a device address.
    /// The caller must not release/reuse that buffer until a genuine retire
    /// event (or confirmed DMA retirement following abort).
    pub(super) fn stage(&mut self, out: &mut [u8]) -> Result<Packet, Error> {
        if self.outstanding.is_some() {
            return Err(Error::PacketOutstanding);
        }
        let (kind, length) = match self.phase {
            Phase::Header => {
                let length = H2C_HEADER + self.image.base_header;
                let dst = out.get_mut(..length).ok_or(Error::BufferTooSmall)?;
                // H2C delivery type 0, category MAC=1, class FWDL=3,
                // function FWHDR_DL=0. Total length includes the H2C header.
                let first = 0x0d | (u32::from(self.h2c_sequence) << 24);
                dst[..4].copy_from_slice(&first.to_le_bytes());
                dst[4..8].copy_from_slice(&(length as u32).to_le_bytes());
                dst[8..].copy_from_slice(&self.image.bytes[..self.image.base_header]);
                // Replace only V0 W7 part size; preserve all other fields.
                dst[H2C_HEADER + 28..H2C_HEADER + 30]
                    .copy_from_slice(&(CHUNK_BYTES as u16).to_le_bytes());
                (PacketKind::Header, length)
            }
            Phase::Data => {
                let section = self.image.section(self.section).ok_or(Error::WrongPhase)?;
                let rest = &section.data[self.offset..];
                let length = rest.len().min(CHUNK_BYTES);
                let dst = out.get_mut(..length).ok_or(Error::BufferTooSmall)?;
                dst.copy_from_slice(&rest[..length]);
                (PacketKind::Section { index: self.section, offset: self.offset }, length)
            }
            _ => return Err(Error::WrongPhase),
        };
        let packet = Packet { epoch: self.epoch, ordinal: self.ordinal, kind, length };
        self.outstanding = Some(packet);
        Ok(packet)
    }

    /// Accept only the exact pending token, and only after the hardware owner
    /// has independently proved that its DMA buffer is retired. A failed
    /// transfer is terminal, even if its buffer has been safely returned.
    pub(super) fn retire(&mut self, packet: Packet, transfer_succeeded: bool) -> Result<(), Error> {
        if self.outstanding != Some(packet) {
            return Err(Error::WrongCompletion);
        }
        self.outstanding = None;
        if self.phase == Phase::Fault || !transfer_succeeded {
            self.phase = Phase::Fault;
            return Err(Error::TransportFailed);
        }
        self.ordinal += 1; // <= 10 sections with 24-bit lengths.
        match packet.kind {
            PacketKind::Header => self.phase = Phase::AwaitFwdlPath,
            PacketKind::Section { .. } => {
                let section = self.image.section(self.section).ok_or(Error::WrongPhase)?;
                self.offset += packet.length;
                if self.offset == section.data.len() {
                    self.section += 1;
                    self.offset = 0;
                    if self.section == self.image.count() {
                        self.phase = Phase::AwaitFirmwareInit;
                    }
                }
            }
        }
        Ok(())
    }

    /// Timeout/abort must not clear an outstanding ownership obligation.
    pub(super) fn abort(&mut self) {
        self.phase = Phase::Fault;
    }
}
