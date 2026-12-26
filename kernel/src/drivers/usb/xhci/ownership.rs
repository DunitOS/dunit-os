//! Checked xHCI register extents and USB legacy-ownership handshake.
//! Intel xHCI 1.2 §§4.22.1, 5, 7.1. No operational register access here.
use core::ops::Range;

const KNOWN_CAP_BYTES: usize = 0x20;
const PORTS: usize = 0x400;
const PORT_STRIDE: usize = 0x10;
const INTERRUPTER0_END: usize = 0x40;
const MAX_CAPS: usize = 64;
const BIOS_OWNED: u32 = 1 << 16;
const OS_OWNED: u32 = 1 << 24;
const LEGACY: u32 = 1;
const SMI_ENABLE: u32 = (1 << 0) | (1 << 4) | (7 << 13);
const PRESERVE: u32 = (7 << 1) | (0xff << 5) | (7 << 17);
const SMI_W1C: u32 = 7 << 29;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Error {
    RegisterExtent,
    ExtendedCapability,
    OwnershipTimeout,
    LegacySmi,
}
#[derive(Clone, Debug)]
pub(super) struct Layout {
    aperture: usize,
    operational: Range<usize>,
    doorbells: Range<usize>,
    runtime: Range<usize>,
}
fn span(start: usize, len: usize, aperture: usize) -> Option<Range<usize>> {
    let end = start.checked_add(len)?;
    (len != 0 && end <= aperture).then_some(start..end)
}
fn overlap(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

impl Layout {
    pub fn new(
        aperture: usize,
        cap_length: usize,
        slots: usize,
        ports: usize,
        doorbell_offset: usize,
        runtime_offset: usize,
    ) -> Result<Self, Error> {
        if cap_length < KNOWN_CAP_BYTES
            || cap_length > 0xff
            || cap_length % 4 != 0
            || slots == 0
            || slots > 255
            || ports == 0
            || ports > 255
            || doorbell_offset % 4 != 0
            || runtime_offset % 32 != 0
        {
            return Err(Error::RegisterExtent);
        }
        let operational_bytes = ports
            .checked_mul(PORT_STRIDE)
            .and_then(|n| PORTS.checked_add(n))
            .ok_or(Error::RegisterExtent)?;
        let operational =
            span(cap_length, operational_bytes, aperture).ok_or(Error::RegisterExtent)?;
        let doorbells =
            span(doorbell_offset, (slots + 1) * 4, aperture).ok_or(Error::RegisterExtent)?;
        let runtime =
            span(runtime_offset, INTERRUPTER0_END, aperture).ok_or(Error::RegisterExtent)?;
        let capability = 0..cap_length;
        if overlap(&capability, &doorbells)
            || overlap(&capability, &runtime)
            || overlap(&operational, &doorbells)
            || overlap(&operational, &runtime)
            || overlap(&doorbells, &runtime)
        {
            return Err(Error::RegisterExtent);
        }
        Ok(Self {
            aperture,
            operational,
            doorbells,
            runtime,
        })
    }

    /// Extended capabilities may lie after the fixed capability registers
    /// but must never alias the operational, port, doorbell or interrupter
    /// registers that belong to a different owner.
    fn ext_span(&self, offset: usize, bytes: usize) -> Result<(), Error> {
        let r = span(offset, bytes, self.aperture).ok_or(Error::ExtendedCapability)?;
        if offset < KNOWN_CAP_BYTES
            || offset % 4 != 0
            || overlap(&r, &self.operational)
            || overlap(&r, &self.doorbells)
            || overlap(&r, &self.runtime)
        {
            return Err(Error::ExtendedCapability);
        }
        Ok(())
    }
}

pub(super) trait Access {
    fn read32(&mut self, offset: usize) -> u32;
    fn write_os_byte(&mut self, offset: usize, value: u8);
    fn write32(&mut self, offset: usize, value: u32);
    fn pause(&mut self);
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Handoff {
    NotRequired,
    Claimed,
}

/// Validate the entire bounded capability chain before writing *anything*.
/// If a legacy cap exists, write only the OS-owned byte and require positive
/// OS-owned/BIOS-released readback before touching SMI control.
pub(super) fn claim(
    io: &mut impl Access,
    layout: &Layout,
    hccparams1: u32,
    max_polls: usize,
) -> Result<Handoff, Error> {
    let mut offset = ((hccparams1 >> 16) as usize) * 4;
    let mut legacy = None;
    for _ in 0..MAX_CAPS {
        if offset == 0 {
            break;
        }
        layout.ext_span(offset, 4)?;
        let cap = io.read32(offset);
        if cap == u32::MAX || cap & 0xff == 0 {
            return Err(Error::ExtendedCapability);
        }
        let bytes = if cap & 0xff == LEGACY {
            layout.ext_span(offset, 8)?;
            if legacy.replace(offset).is_some() {
                return Err(Error::ExtendedCapability);
            }
            8
        } else {
            4
        };
        let next = ((cap >> 8) & 0xff) as usize * 4;
        if next == 0 {
            offset = 0;
            break;
        }
        if next < bytes {
            return Err(Error::ExtendedCapability);
        }
        offset = offset.checked_add(next).ok_or(Error::ExtendedCapability)?;
    }
    if offset != 0 {
        return Err(Error::ExtendedCapability);
    }
    let Some(legacy) = legacy else {
        return Ok(Handoff::NotRequired);
    };
    let initial = io.read32(legacy);
    if initial == u32::MAX || initial & 0xff != LEGACY {
        return Err(Error::ExtendedCapability);
    }
    if initial & OS_OWNED == 0 {
        io.write_os_byte(legacy + 3, ((initial >> 24) as u8) | 1);
    }
    let mut owned = false;
    for _ in 0..max_polls {
        let value = io.read32(legacy);
        if value == u32::MAX || value & 0xff != LEGACY {
            return Err(Error::ExtendedCapability);
        }
        if value & (BIOS_OWNED | OS_OWNED) == OS_OWNED {
            owned = true;
            break;
        }
        io.pause();
    }
    if !owned {
        return Err(Error::OwnershipTimeout);
    }

    let ctl = io.read32(legacy + 4);
    if ctl == u32::MAX {
        return Err(Error::LegacySmi);
    }
    // Preserve RsvdP, write zero to RsvdZ, disable all SMI enable bits,
    // acknowledge only the currently asserted RW1C events. RO USBSTS
    // shadow bits are not controls.
    io.write32(legacy + 4, (ctl & PRESERVE) | (ctl & SMI_W1C));
    let after = io.read32(legacy + 4);
    let status = io.read32(legacy);
    if after == u32::MAX
        || after & SMI_ENABLE != 0
        || status == u32::MAX
        || status & (BIOS_OWNED | OS_OWNED) != OS_OWNED
        || status & 0xff != LEGACY
    {
        return Err(Error::LegacySmi);
    }
    Ok(Handoff::Claimed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{collections::BTreeMap, vec, vec::Vec};
    struct Fake {
        values: BTreeMap<usize, u32>,
        writes: Vec<(usize, u32)>,
        polls: usize,
        release: Option<usize>,
        refuse_smi: bool,
    }
    impl Fake {
        fn new() -> Self {
            Self {
                values: BTreeMap::new(),
                writes: vec![],
                polls: 0,
                release: None,
                refuse_smi: false,
            }
        }
    }
    impl Access for Fake {
        fn read32(&mut self, o: usize) -> u32 {
            if o == 0x20 && self.release.is_some_and(|n| self.polls >= n) {
                *self.values.get_mut(&o).unwrap() &= !BIOS_OWNED;
            }
            *self.values.get(&o).unwrap_or(&u32::MAX)
        }
        fn write_os_byte(&mut self, o: usize, v: u8) {
            self.writes.push((o, v as u32));
            let x = self.values.get_mut(&(o - 3)).unwrap();
            *x = (*x & 0x00ff_ffff) | (u32::from(v) << 24);
        }
        fn write32(&mut self, o: usize, v: u32) {
            self.writes.push((o, v));
            if !self.refuse_smi {
                self.values.insert(o, v & !SMI_W1C);
            }
        }
        fn pause(&mut self) {
            self.polls += 1;
        }
    }
    fn layout() -> Layout {
        Layout::new(0x4000, 0x40, 64, 8, 0x1000, 0x2000).unwrap()
    }
    #[test]
    fn rejects_register_overflow_alias_and_alignment() {
        for args in [
            (0x1000, 0x40, 64, 8, 0x1000, 0x2000),
            (0x4000, 0x40, 64, 8, 0x400, 0x2000),
            (0x4000, 0x40, 64, 8, 0x1000, 0x1020),
            (0x4000, 0x40, 64, 8, 0x1001, 0x2000),
            (0x4000, 0x40, 64, 8, usize::MAX - 3, 0x2000),
            (0x4000, 0x40, 0, 8, 0x1000, 0x2000),
        ] {
            assert!(Layout::new(args.0, args.1, args.2, args.3, args.4, args.5).is_err());
        }
    }
    #[test]
    fn firmware_release_precedes_smi_and_preserves_reserved_bits() {
        let mut f = Fake::new();
        f.values.insert(0x20, LEGACY | BIOS_OWNED | 0x8000_0000);
        f.values
            .insert(0x24, SMI_ENABLE | PRESERVE | SMI_W1C | 0x10000);
        f.release = Some(3);
        assert_eq!(claim(&mut f, &layout(), 8 << 16, 8), Ok(Handoff::Claimed));
        assert_eq!(f.polls, 3);
        assert_eq!(f.writes, [(0x23, 0x81), (0x24, PRESERVE | SMI_W1C)]);
    }
    #[test]
    fn firmware_timeout_never_touches_smi_or_bios_semaphore() {
        let mut f = Fake::new();
        f.values.insert(0x20, LEGACY | BIOS_OWNED);
        f.values.insert(0x24, SMI_ENABLE);
        assert_eq!(
            claim(&mut f, &layout(), 8 << 16, 4),
            Err(Error::OwnershipTimeout)
        );
        assert_eq!(f.writes, [(0x23, 1)]);
        assert_eq!(f.polls, 4);
        assert_eq!(f.values[&0x24], SMI_ENABLE);
        assert_ne!(f.values[&0x20] & BIOS_OWNED, 0);
    }
    #[test]
    fn malformed_chain_and_duplicate_legacy_are_read_only() {
        let mut f = Fake::new();
        f.values.insert(0x20, LEGACY | (1 << 8)); // link into legacy control
        assert_eq!(
            claim(&mut f, &layout(), 8 << 16, 8),
            Err(Error::ExtendedCapability)
        );
        assert!(f.writes.is_empty());
        f.values.insert(0x20, LEGACY | (2 << 8));
        f.values.insert(0x28, LEGACY);
        assert_eq!(
            claim(&mut f, &layout(), 8 << 16, 8),
            Err(Error::ExtendedCapability)
        );
        assert!(f.writes.is_empty());
        assert_eq!(
            claim(&mut f, &layout(), 16 << 16, 8),
            Err(Error::ExtendedCapability)
        );
        assert!(f.writes.is_empty());
    }
    #[test]
    fn missing_legacy_is_not_a_fake_handoff_and_refused_smi_fails() {
        let mut f = Fake::new();
        f.values.insert(0x20, 2);
        assert_eq!(
            claim(&mut f, &layout(), 8 << 16, 8),
            Ok(Handoff::NotRequired)
        );
        assert!(f.writes.is_empty());
        f.values.insert(0x20, LEGACY);
        f.values.insert(0x24, SMI_ENABLE);
        f.refuse_smi = true;
        assert_eq!(claim(&mut f, &layout(), 8 << 16, 8), Err(Error::LegacySmi));
    }
}
