//! Radio setup commands for the AX200 and AX201 HR2 firmware API 77 profiles.
//!
//! Layouts follow Intel iwlwifi's fw/api headers and OpenBSD iwx. The
//! transport applies the wide header to legacy commands. Both reference
//! drivers leave its version byte zero for these requests.

use super::command::CommandId;

const LEGACY_GROUP: u8 = 0;
const SYSTEM_GROUP: u8 = 2;
const PHY_OPS_GROUP: u8 = 4;

pub(super) const TX_ANTENNA: CommandId = CommandId {
    opcode: 0x98,
    group: LEGACY_GROUP,
    version: 0,
};
pub(super) const BT_COEX: CommandId = CommandId {
    opcode: 0x9b,
    group: LEGACY_GROUP,
    version: 0,
};
pub(super) const SOC: CommandId = CommandId {
    opcode: 0x01,
    group: SYSTEM_GROUP,
    version: 0,
};
pub(super) const THERMAL: CommandId = CommandId {
    opcode: 0x04,
    group: PHY_OPS_GROUP,
    version: 0,
};
pub(super) const DEVICE_POWER: CommandId = CommandId {
    opcode: 0x77,
    group: LEGACY_GROUP,
    version: 0,
};
pub(super) const BEACON_FILTER: CommandId = CommandId {
    opcode: 0xd2,
    group: LEGACY_GROUP,
    version: 0,
};
pub(super) const CT_KILL_NOTIFICATION: (u8, u8) = (PHY_OPS_GROUP, 0xfe);

const BT_COEX_NW: u32 = 1;
const BT_COEX_MPLUT: u32 = 1;
const BT_COEX_SYNC2SCO: u32 = 1 << 2;
const BT_COEX_HIGH_BAND_RET: u32 = 1 << 4;
/// Standard coexistence mode for the supported images with MPLUT capability.
pub(super) const BT_COEX_BODY: [u8; 8] = le_words(
    BT_COEX_NW,
    BT_COEX_MPLUT | BT_COEX_SYNC2SCO | BT_COEX_HIGH_BAND_RET,
);

/// A zero trip count delegates critical-temperature kill and TX backoff to
/// firmware. The eight LE16 threshold entries are reserved for trip reports.
pub(super) const THERMAL_BODY: [u8; 20] = [0; 20];

/// CAM mode clears the firmware power-saving flag and zeroes the reserved word.
pub(super) const DEVICE_POWER_BODY: [u8; 4] = [0; 4];

/// Disable firmware beacon filtering and beacon abort for the survey.
pub(super) const BEACON_FILTER_OFF: [u8; 60] = [0; 60];

const TX_CHAIN_SHIFT: u32 = 16;
const RX_CHAIN_SHIFT: u32 = 20;
const PHY_CHAIN_MASK: u32 = 0x0f;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct AntennaMasks {
    pub(super) tx: u8,
    pub(super) rx: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    NoTxAntenna,
    NoRxAntenna,
}

/// Apply nonzero NVM antenna masks to the corresponding firmware PHY masks.
pub(super) fn antenna_masks(
    phy_config: u32,
    nvm_tx_chains: u32,
    nvm_rx_chains: u32,
) -> Result<AntennaMasks, Error> {
    let tx = antenna_mask(phy_config >> TX_CHAIN_SHIFT, nvm_tx_chains);
    let rx = antenna_mask(phy_config >> RX_CHAIN_SHIFT, nvm_rx_chains);
    if tx == 0 {
        return Err(Error::NoTxAntenna);
    }
    if rx == 0 {
        return Err(Error::NoRxAntenna);
    }
    Ok(AntennaMasks { tx, rx })
}

fn antenna_mask(phy_chain: u32, nvm_chains: u32) -> u8 {
    let firmware = phy_chain & PHY_CHAIN_MASK;
    if nvm_chains == 0 {
        firmware as u8
    } else {
        (firmware & nvm_chains) as u8
    }
}

pub(super) const fn tx_antenna_body(mask: u8) -> [u8; 4] {
    (mask as u32).to_le_bytes()
}

const SOC_DISCRETE: u32 = 1;
const SOC_LOW_LATENCY: u32 = 1 << 1;
const SOC_LTR_DELAY_200_US: u32 = 1 << 2;
const SOC_LTR_DELAY_2500_US: u32 = 2 << 2;
/// Encode the SOC v2 settings for Linux's discrete, Qu and Qu long-latency
/// transport profiles. The selected scan v15 API supports low-latency XTAL.
pub(super) fn soc_body(device_id: u16) -> Option<[u8; 8]> {
    let (flags, latency) = match device_id {
        0x2723 => (SOC_DISCRETE, 0),
        0x02f0 => (SOC_LTR_DELAY_200_US, 500),
        0xa0f0 => (SOC_LTR_DELAY_2500_US | SOC_LOW_LATENCY, 12_000),
        _ => return None,
    };
    Some(le_words(flags, latency))
}

const fn le_words(first: u32, second: u32) -> [u8; 8] {
    let [a, b, c, d] = first.to_le_bytes();
    let [e, f, g, h] = second.to_le_bytes();
    [a, b, c, d, e, f, g, h]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_radio_command_ids_and_payloads() {
        let ids = [
            TX_ANTENNA,
            BT_COEX,
            SOC,
            THERMAL,
            DEVICE_POWER,
            BEACON_FILTER,
        ];
        let headers = ids.map(|id| (id.group, id.opcode, id.version));
        assert_eq!(
            headers,
            [
                (0, 0x98, 0),
                (0, 0x9b, 0),
                (2, 1, 0),
                (4, 4, 0),
                (0, 0x77, 0),
                (0, 0xd2, 0),
            ]
        );
        assert_eq!(CT_KILL_NOTIFICATION, (4, 0xfe));
        assert_eq!(tx_antenna_body(3), [3, 0, 0, 0]);
        assert_eq!(BT_COEX_BODY, [1, 0, 0, 0, 0x15, 0, 0, 0]);
        assert_eq!(THERMAL_BODY, [0; 20]);
        assert_eq!(DEVICE_POWER_BODY, [0; 4]);
        assert_eq!(BEACON_FILTER_OFF, [0; 60]);
    }

    #[test]
    fn uses_firmware_masks_when_nvm_leaves_a_chain_unspecified() {
        let sku = 0x0033_0018; // TX and RX AB in the official API 77 images.
        assert_eq!(antenna_masks(sku, 0, 0), Ok(AntennaMasks { tx: 3, rx: 3 }));
        assert_eq!(antenna_masks(sku, 0, 1), Ok(AntennaMasks { tx: 3, rx: 1 }));
        assert_eq!(antenna_masks(sku, 2, 0), Ok(AntennaMasks { tx: 2, rx: 3 }));
        assert_eq!(antenna_masks(sku, 7, 2), Ok(AntennaMasks { tx: 3, rx: 2 }));
    }

    #[test]
    fn rejects_empty_or_incompatible_antenna_masks() {
        assert_eq!(antenna_masks(0x0030_0018, 3, 3), Err(Error::NoTxAntenna));
        assert_eq!(antenna_masks(0x0003_0018, 3, 0), Err(Error::NoRxAntenna));
        assert_eq!(antenna_masks(0x0033_0018, 4, 0), Err(Error::NoTxAntenna));
        assert_eq!(
            antenna_masks(0x0033_0018, 0, 1 << 16),
            Err(Error::NoRxAntenna)
        );
    }

    #[test]
    fn encodes_platform_latency_and_low_latency_xtal_support() {
        assert_eq!(soc_body(0x2723), Some([1, 0, 0, 0, 0, 0, 0, 0]));
        assert_eq!(soc_body(0x02f0), Some([4, 0, 0, 0, 0xf4, 1, 0, 0]));
        assert_eq!(soc_body(0xa0f0), Some([0x0a, 0, 0, 0, 0xe0, 0x2e, 0, 0]));
        assert_eq!(soc_body(0x51f0), None);
    }
}
