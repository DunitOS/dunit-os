//! PCI candidates and Intel firmware names. CNVi radio/stepping checks belong
//! to the hardware transport before any candidate is loaded.
//!
//! Sources: Linux iwlwifi pcie/drv.c and cfg/{9000,22000,ax210}.c, Lenovo X390
//! PSREF, and the MSI A11M / B12M PCI inventories in bare-metal-msi-modern-15.md.

use super::firmware::Layout;
use super::intel_csr::RF_TYPE_MASK;

const INTEL: u16 = 0x8086;
const MEDIATEK: u16 = 0x14c3;

pub(super) struct FirmwareSpec {
    pub(super) path: &'static str,
    pub(super) api: u32,
    pub(super) layout: Layout,
}

pub(super) struct Profile {
    pub(super) name: &'static str,
    pub(super) firmware: &'static [FirmwareSpec],
    pub(super) csr: Option<CsrProfile>,
}

#[derive(Clone, Copy)]
pub(super) enum CsrProfile {
    RevisionOnly,
    Qu,
    QuZ,
    So,
    UnspecifiedCnvi,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum MatchError {
    MissingRfId,
    UnexpectedRfId,
    UnsupportedRevision,
}

impl CsrProfile {
    pub(super) fn reads_rf_id(self) -> bool {
        !matches!(self, Self::RevisionOnly)
    }

    pub(super) fn match_firmware(
        self,
        raw_revision: u32,
        rf_id: Option<u32>,
    ) -> Result<Option<&'static FirmwareSpec>, MatchError> {
        if matches!(self, Self::RevisionOnly | Self::UnspecifiedCnvi) {
            return Ok(None);
        }
        // Linux iwlwifi and OpenBSD iwx move the raw step bits into the
        // older encoding before matching the Qu, QuZ and So revisions.
        let revision = (raw_revision & 0xfff0) | ((raw_revision & 3) << 2);
        let firmware = match (self, revision) {
            (Self::Qu, 0x334) => &FIRMWARE_QU_B,
            (Self::Qu, 0x338) => &FIRMWARE_QU_C,
            (Self::Qu | Self::QuZ, 0x354) => &FIRMWARE_QUZ,
            (Self::So, 0x370) => &FIRMWARE_SO,
            _ => return Err(MatchError::UnsupportedRevision),
        };
        // The subsystem is already pinned to AX201. A reported HR2 radio
        // also distinguishes it from HR1, JF, and the other CNVi companions.
        const RF_TYPE_HR2: u32 = 0x10a;
        const DUAL_BAND_CONCURRENT: u32 = 1 << 28;
        let rf_id = rf_id.ok_or(MatchError::MissingRfId)?;
        if rf_id & (RF_TYPE_MASK | DUAL_BAND_CONCURRENT) != RF_TYPE_HR2 << 12 {
            return Err(MatchError::UnexpectedRfId);
        }
        Ok(Some(firmware))
    }
}

const FIRMWARE_9000: FirmwareSpec = FirmwareSpec {
    path: "/system/firmware/intel/iwlwifi/iwlwifi-9000-pu-b0-jf-b0-46.ucode",
    api: 46,
    layout: Layout::SeparateInit,
};
const FIRMWARE_CC: FirmwareSpec = FirmwareSpec {
    path: "/system/firmware/intel/iwlwifi/iwlwifi-cc-a0-77.ucode",
    api: 77,
    layout: Layout::Unified,
};
const FIRMWARE_QU_B: FirmwareSpec = FirmwareSpec {
    path: "/system/firmware/intel/iwlwifi/iwlwifi-Qu-b0-hr-b0-77.ucode",
    api: 77,
    layout: Layout::Unified,
};
const FIRMWARE_QU_C: FirmwareSpec = FirmwareSpec {
    path: "/system/firmware/intel/iwlwifi/iwlwifi-Qu-c0-hr-b0-77.ucode",
    api: 77,
    layout: Layout::Unified,
};
const FIRMWARE_QUZ: FirmwareSpec = FirmwareSpec {
    path: "/system/firmware/intel/iwlwifi/iwlwifi-QuZ-a0-hr-b0-77.ucode",
    api: 77,
    layout: Layout::Unified,
};
const FIRMWARE_SO: FirmwareSpec = FirmwareSpec {
    path: "/system/firmware/intel/iwlwifi/iwlwifi-so-a0-hr-b0-89.ucode",
    api: 89,
    layout: Layout::Unified,
};

pub(super) fn lookup(vendor: u16, device: u16, subvendor: u16, subdevice: u16) -> Option<Profile> {
    use CsrProfile::{Qu, QuZ, RevisionOnly, So, UnspecifiedCnvi};

    let (name, firmware, csr): (&str, &[FirmwareSpec], Option<CsrProfile>) =
        match (vendor, device, subvendor, subdevice) {
            // The Cannon Point-LP function is shared by AC 9560 and some 946x
            // modules. Linux uses the same firmware family for these JF radios.
            (INTEL, 0x9df0, _, _) => ("Intel 9000 CNVi", &[FIRMWARE_9000], Some(RevisionOnly)),
            (INTEL, 0x2723, _, _) => ("Intel AX200", &[FIRMWARE_CC], Some(RevisionOnly)),
            (INTEL, 0x02f0, INTEL, 0x0074) => ("Intel AX201 QuZ", &[FIRMWARE_QUZ], Some(QuZ)),
            (INTEL, 0xa0f0, INTEL, 0x0074) => (
                "Intel AX201 Qu",
                &[FIRMWARE_QU_B, FIRMWARE_QU_C, FIRMWARE_QUZ],
                Some(Qu),
            ),
            (INTEL, 0x51f0, INTEL, 0x0074) => ("Intel AX201 So", &[FIRMWARE_SO], Some(So)),
            (INTEL, 0x02f0 | 0xa0f0 | 0x51f0 | 0x51f1, _, _) => {
                ("Intel CNVi", &[], Some(UnspecifiedCnvi))
            }
            (MEDIATEK, 0x0608, _, _) => ("MediaTek MT7921", &[], None),
            _ => return None,
        };
    Some(Profile {
        name,
        firmware,
        csr,
    })
}
