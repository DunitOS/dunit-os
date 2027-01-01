//! PCI candidates and Intel firmware names. CNVi radio/stepping checks belong
//! to the hardware transport before any candidate is loaded.
//!
//! Sources: Linux iwlwifi pcie/drv.c and cfg/{9000,22000,ax210}.c, Lenovo X390
//! PSREF, and the MSI A11M / B12M PCI inventories in bare-metal-msi-modern-15.md.
//! Non-Intel labels are inventory only, from Linux v6.15 rtlwifi/rtw88/rtw89,
//! ath9k/ath10k/ath11k/ath12k and mt76 PCI ID tables; no transport is selected.

use super::firmware::Layout;
use super::intel_csr::RF_TYPE_MASK;

const INTEL: u16 = 0x8086;
const MEDIATEK: u16 = 0x14c3;
const REALTEK: u16 = 0x10ec;
const ATHEROS: u16 = 0x168c;
const QUALCOMM: u16 = 0x17cb;
const ITTIM: u16 = 0x0b48;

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
            // Exact upstream PCI aliases only. Firmware/CSR ownership is
            // deliberately absent until each transport is implemented and verified.
            (REALTEK, 0xb723, _, _) => ("Realtek RTL8723BE", &[], None),
            (REALTEK, 0xb821 | 0xc821, _, _) => ("Realtek RTL8821CE", &[], None),
            (REALTEK, 0xb822, _, _) => ("Realtek RTL8822BE", &[], None),
            (REALTEK, 0xc822 | 0xc82f, _, _) => ("Realtek RTL8822CE", &[], None),
            (REALTEK, 0x8852 | 0xa85a, _, _) => ("Realtek RTL8852AE", &[], None),
            (REALTEK, 0xb852 | 0xb85b, _, _) => ("Realtek RTL8852BE", &[], None),
            (REALTEK, 0xc852, _, _) => ("Realtek RTL8852CE", &[], None),
            (ATHEROS, 0x0030, _, _) => ("Qualcomm Atheros AR9300", &[], None),
            (ATHEROS, 0x0032, _, _) => ("Qualcomm Atheros AR9485", &[], None),
            (ATHEROS, 0x0033, _, _) => ("Qualcomm Atheros AR9580", &[], None),
            (ATHEROS, 0x0034, _, _) => ("Qualcomm Atheros AR9462", &[], None),
            (ATHEROS, 0x003c, _, _) => ("Qualcomm Atheros QCA988X", &[], None),
            (ATHEROS, 0x003e, _, _) => ("Qualcomm Atheros QCA6174", &[], None),
            (ATHEROS, 0x0041, _, _) => ("Qualcomm Atheros QCA6164", &[], None),
            // ath10k's PCI table uses 0042 for QCA9377; hw.h also names
            // this value QCA6174_3_2. The PCI label is not a chip revision.
            (ATHEROS, 0x0042, _, _) => ("Qualcomm Atheros QCA9377 candidate", &[], None),
            (QUALCOMM, 0x1101, _, _) => ("Qualcomm QCA6390", &[], None),
            (QUALCOMM, 0x1103, _, _) => ("Qualcomm WCN6855", &[], None),
            (QUALCOMM, 0x1104, _, _) => ("Qualcomm QCN9074", &[], None),
            (QUALCOMM, 0x1107, _, _) => ("Qualcomm WCN7850", &[], None),
            (QUALCOMM, 0x1109, _, _) => ("Qualcomm QCN9274", &[], None),
            (MEDIATEK, 0x0608 | 0x7961, _, _) => ("MediaTek MT7921", &[], None),
            (MEDIATEK, 0x0616 | 0x7922, _, _) | (ITTIM, 0x7922, _, _) => ("MediaTek MT7922", &[], None),
            (MEDIATEK, 0x7920, _, _) => ("MediaTek MT7920", &[], None),
            (MEDIATEK, 0x0717 | 0x7925, _, _) => ("MediaTek MT7925", &[], None),
            _ => return None,
        };
    Some(Profile {
        name,
        firmware,
        csr,
    })
}
