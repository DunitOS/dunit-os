//! Exact official API 77 image identity shared by the native boot diagnostic
//! and the MLD wire-layout builders. Identity is not DMA or RF authorization.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Api77Family {
    Cc,
    QuB,
    QuC,
    QuZ,
}

struct FirmwarePin {
    family: Api77Family,
    bytes: usize,
    sha256: [u8; 32],
}

// Official linux-firmware commit 397a1b97fc3659ced2f46c7db9ad36c7dbc5ce37,
// firmware build 77.864baa2e.0. All four were independently confirmed to
// advertise MLD bit 110 and COEX_HIGH_PRIO bit 61 and to lack the explicit
// group-3 MAC_CONFIG version row. Do not apply a version-1 fallback to an
// arbitrary firmware merely because its metadata looks similar.
const PINS: [FirmwarePin; 4] = [
    // iwlwifi-cc-a0-77.ucode; upstream Git blob 25523b29609629ec4c12b234692fe3777a0624be
    FirmwarePin { family: Api77Family::Cc, bytes: 1_367_700, sha256: [
        0x10, 0xa1, 0xfe, 0x60, 0xf7, 0x59, 0xa2, 0xc8, 0x34, 0x9b, 0xa1, 0xda, 0x4e, 0xa8, 0x2c, 0x72,
        0x24, 0x53, 0x9d, 0x5b, 0x19, 0x2a, 0x44, 0x95, 0xb8, 0x08, 0x6d, 0x23, 0x2a, 0xb7, 0x77, 0xa2,
    ]},
    // iwlwifi-Qu-b0-hr-b0-77.ucode; upstream Git blob 084932144b450c92789f94a3ed5df775857497ae
    FirmwarePin { family: Api77Family::QuB, bytes: 1_406_184, sha256: [
        0xfd, 0x89, 0x55, 0x01, 0x3d, 0xa5, 0xc5, 0xd1, 0xc2, 0x83, 0xdf, 0xa8, 0x0c, 0x3c, 0x6a, 0xc8,
        0x6d, 0x52, 0x81, 0xf7, 0xea, 0x5c, 0x08, 0xc3, 0x89, 0xc3, 0xc5, 0x82, 0x10, 0xc8, 0x02, 0x17,
    ]},
    // iwlwifi-Qu-c0-hr-b0-77.ucode; upstream Git blob 38cc047525aa0d87ac930f533c31f37f089629f0
    FirmwarePin { family: Api77Family::QuC, bytes: 1_406_200, sha256: [
        0x4c, 0x58, 0xc4, 0xb5, 0xf0, 0x6e, 0xdb, 0x55, 0x88, 0x93, 0x42, 0xb8, 0x56, 0x97, 0xe4, 0x8c,
        0x7b, 0x20, 0x6e, 0x97, 0xa6, 0x7b, 0x9c, 0xd0, 0x37, 0x4b, 0x98, 0xf2, 0x6e, 0xaf, 0x5f, 0x13,
    ]},
    // iwlwifi-QuZ-a0-hr-b0-77.ucode; upstream Git blob acd52f61098cd87108646059656138d020205699
    FirmwarePin { family: Api77Family::QuZ, bytes: 1_406_320, sha256: [
        0x64, 0xda, 0xf4, 0xe6, 0x7f, 0x10, 0x72, 0x49, 0xd1, 0x35, 0x30, 0x14, 0xd4, 0x1f, 0x11, 0x6c,
        0xc8, 0xa4, 0x81, 0x22, 0xdb, 0x1a, 0x3d, 0x82, 0xb7, 0x9f, 0xde, 0x29, 0x22, 0x11, 0xdb, 0xdc,
    ]},
];

impl Api77Family {
    pub(crate) const fn firmware_path(self) -> &'static str {
        match self {
            Self::Cc => "/system/firmware/intel/iwlwifi/iwlwifi-cc-a0-77.ucode",
            Self::QuB => "/system/firmware/intel/iwlwifi/iwlwifi-Qu-b0-hr-b0-77.ucode",
            Self::QuC => "/system/firmware/intel/iwlwifi/iwlwifi-Qu-c0-hr-b0-77.ucode",
            Self::QuZ => "/system/firmware/intel/iwlwifi/iwlwifi-QuZ-a0-hr-b0-77.ucode",
        }
    }
}

/// Refuse unbounded inputs before hashing. A name or TLV version alone is
/// insufficient to identify this exact firmware build.
pub(crate) fn identify(bytes: &[u8], sha256: impl FnOnce(&[u8]) -> [u8; 32]) -> Option<Api77Family> {
    if !PINS.iter().any(|pin| pin.bytes == bytes.len()) {
        return None;
    }
    let digest = sha256(bytes);
    PINS.iter().find(|pin| pin.bytes == bytes.len() && pin.sha256 == digest)
        .map(|pin| pin.family)
}

/// The CSR-selected filename must identify the same official image family.
pub(crate) fn verify_selected(
    path: &str,
    bytes: &[u8],
    sha256: impl FnOnce(&[u8]) -> [u8;32],
) -> Option<Api77Family> {
    identify(bytes, sha256).filter(|family| family.firmware_path() == path)
}
