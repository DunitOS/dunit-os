//! PHY context layout witness for Intel Gen2 API 77. Serialization only.
//!
//! Reference: Intel iwlwifi in Linux v6.15, fw/api/{context,phy-ctxt,datapath}.h
//! and mvm/phy-ctxt.c. The v4 PHY body has a reserved rxchain word; RLC v2
//! configures RX chains separately with a wide command header version of 2.
//! Only the proven wide, single-LMAC layout is accepted. This module is NOT
//! wired to the transport and confers no regulatory permission to transmit.

use super::{
    command::CommandId,
    firmware::{Gen2Sections, PhyLayoutWitness},
    nvm::Info,
    radio,
    scan::Domain,
};

pub(super) const PHY_CONTEXT: CommandId = CommandId {
    opcode: 0x08,
    group: 0, // Existing transport translates legacy group 0 to wire group 1.
    version: 0,
};

pub(super) const RLC_CONFIG: CommandId = CommandId {
    opcode: 0x08,
    group: 5, // DATA_PATH_GROUP
    version: 2,
};

const PHY_BYTES: usize = 32;
const RLC_BYTES: usize = 32;
const ACTION_ADD: u32 = 1;
const ACTION_REMOVE: u32 = 3;
const NUM_PHY_CONTEXTS: u8 = 3;
const BAND_5_GHZ: u8 = 0;
const BAND_2_GHZ: u8 = 1;
const RX_CHAIN_VALID_SHIFT: u32 = 1;
const RX_CHAIN_IDLE_SHIFT: u32 = 10;
const RX_CHAIN_ACTIVE_SHIFT: u32 = 12;
const CHAIN_MASK: u8 = 0b111;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ContextKey {
    pub(super) id: u8,
    pub(super) color: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct RxChains {
    pub(super) idle: u8,
    pub(super) active: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    UnsupportedFirmware,
    InvalidContext,
    UnprovenNvm,
    InvalidSurveyChannel,
    InvalidAntennaMask,
    InvalidRxChains,
}

/// A candidate 20 MHz channel plan derived from validated metadata. The
/// current Domain preserves passive-valid channels, NOT transmit authorization.
/// Selection for a live association needs separate regulatory permission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct SurveyPlan {
    context: ContextKey,
    channel: u8,
    rx_chain_info: u32,
}

impl SurveyPlan {
    pub(super) fn new(
        firmware: &Gen2Sections<'_>,
        factory: &Info,
        domain: &Domain,
        context: ContextKey,
        channel: u8,
        chains: RxChains,
    ) -> Result<Self, Error> {
        if firmware.phy_layout_witness() != Some(PhyLayoutWitness::V4WideSingleLmacRlc2) {
            return Err(Error::UnsupportedFirmware);
        }
        if context.id >= NUM_PHY_CONTEXTS {
            return Err(Error::InvalidContext);
        }
        if factory.empty_otp || !factory.lar_enabled {
            return Err(Error::UnprovenNvm);
        }
        if !domain.channels().contains(&channel)
            || !factory.nvm_channels().any(|(valid, _)| valid == channel)
        {
            return Err(Error::InvalidSurveyChannel);
        }

        // Reuse the existing firmware/NVM intersection and its zero-NVM-mask
        // fallback to the firmware mask. Do not silently truncate unsupported
        // chain bits: the reference RLC RX chain field accepts A/B/C only.
        let masks = radio::antenna_masks(
            firmware.phy_config(), factory.tx_chains, factory.rx_chains,
        )
        .map_err(|_| Error::InvalidAntennaMask)?;
        if (masks.tx | masks.rx) & !CHAIN_MASK != 0 {
            return Err(Error::InvalidAntennaMask);
        }
        let available = masks.rx.count_ones() as u8;
        if chains.idle == 0 || chains.idle > chains.active || chains.active > available {
            return Err(Error::InvalidRxChains);
        }

        // Policy (including optional Linux RX diversity) is deliberately not
        // inferred here. Counts must be explicitly given and both fit the mask.
        let rx_chain_info =
            (u32::from(masks.rx) << RX_CHAIN_VALID_SHIFT)
            | (u32::from(chains.idle) << RX_CHAIN_IDLE_SHIFT)
            | (u32::from(chains.active) << RX_CHAIN_ACTIVE_SHIFT);
        Ok(Self {
            context,
            channel,
            rx_chain_info,
        })
    }

    /// Immutable, validated survey context identity. This is not permission
    /// to transmit or proof that a firmware ADD has been acknowledged.
    #[cfg(test)]
    pub(super) fn identity(self) -> (ContextKey, u8) {
        (self.context, self.channel)
    }

    /// ADD and its separate RLC_CONFIG body. A future transport must wait for
    /// a successful ADD reply before sending RLC_CONFIG. No submission here.
    pub(super) fn setup(self) -> ([u8; PHY_BYTES], [u8; RLC_BYTES]) {
        let mut rlc = [0; RLC_BYTES];
        rlc[..4].copy_from_slice(&u32::from(self.context.id).to_le_bytes());
        rlc[4..8].copy_from_slice(&self.rx_chain_info.to_le_bytes());
        (self.phy_body(ACTION_ADD), rlc)
    }

    /// REMOVE uses the same ID/color and channel layout; no accompanying RLC.
    pub(super) fn removal(self) -> [u8; PHY_BYTES] {
        self.phy_body(ACTION_REMOVE)
    }

    fn phy_body(self, action: u32) -> [u8; PHY_BYTES] {
        let mut body = [0; PHY_BYTES];
        let id_color = u32::from(self.context.id) | (u32::from(self.context.color) << 8);
        body[..4].copy_from_slice(&id_color.to_le_bytes());
        body[4..8].copy_from_slice(&action.to_le_bytes());
        body[8..12].copy_from_slice(&u32::from(self.channel).to_le_bytes());
        body[12] = if self.channel <= 14 {
            BAND_2_GHZ
        } else {
            BAND_5_GHZ
        };
        // Byte 13: width=20 MHz; byte 14: ctrl position=0.
        // Bytes 16..20: lmac_id=0 (no CDB); bytes 20..24: v4 reserved.
        // DSP flags and all remaining reserved bytes are zero.
        body
    }
}
