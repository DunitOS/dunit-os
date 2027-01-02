//! Pinned Intel API 77 MLD MAC_CONFIG v1 fallback, serialization only.
//!
//! The four known CC/Qu/QuZ images advertise MLD capability but omit the
//! MAC_CONFIG_CMD version record. Intel's upstream fix 93598167dcb confirms
//! version 1 as the fallback; Linux and OpenBSD send the same 52-byte command
//! length. This module supports one ordinary non-HE, non-MLO managed MAC only.
//! No enqueue, association state transition, port authorization, or device I/O.

use super::{command::CommandId, firmware::{self, PhyLayoutWitness}};

pub(super) const MAC_CONFIG: CommandId = CommandId {
    opcode: 0x08,
    group: 3, // MAC_CONF_GROUP (NOT the legacy PHY_CONTEXT command).
    version: 0, // The wide header version is 0, independent of body fallback v1.
};

const MAC_BYTES: usize = 52;
const MAC_CONTEXT_COUNT: u8 = 4;
const ACTION_ADD: u32 = 1;
const ACTION_MODIFY: u32 = 2;
const ACTION_REMOVE: u32 = 3;
const BSS_STA_MAC_TYPE: u32 = 5;
const FILTER_ACCEPT_GRP: u32 = 1 << 2;
const FILTER_ACCEPT_BEACON: u32 = 1 << 3;
const COEX_HIGH_PRIORITY_ENABLE: u16 = 1 << 5;
const RESERVED_FACTORY_MAC: [u8; 6] = [0x02, 0xcc, 0xaa, 0xff, 0xee, 0x00];

#[path = "gen2_pin.rs"]
mod image_pin;
pub(super) use image_pin::Api77Family;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    UnsupportedFirmware,
    InvalidFirmwareMetadata,
    InvalidMacContext,
    InvalidLocalMac,
    InvalidAssociationId,
}

/// Full-image identity evidence, not an authorization to use hardware.
/// The borrow prevents modifying the underlying bytes while making a plan.
#[derive(Clone, Copy)]
pub(super) struct PinnedApi77<'a> {
    _image: &'a [u8],
    family: Api77Family,
}

impl<'a> PinnedApi77<'a> {
    pub(super) fn select(bytes: &'a [u8]) -> Result<Self, Error> {
        let family = image_pin::identify(bytes, crate::entropy::sha256)
            .ok_or(Error::UnsupportedFirmware)?;
        let metadata = firmware::gen2_sections(bytes, 77)
            .map_err(|_| Error::InvalidFirmwareMetadata)?;
        if metadata.phy_config() != 0x0033_0018
            || !metadata.nvm_v4()
            || !metadata.lar_supported()
            || !metadata.supports_passive_scan()
            || !metadata.mld_api_advertised()
            || metadata.phy_layout_witness() != Some(PhyLayoutWitness::V4WideSingleLmacRlc2)
        {
            return Err(Error::InvalidFirmwareMetadata);
        }
        Ok(Self {
            _image: bytes,
            family,
        })
    }

    pub(super) fn family(self) -> Api77Family {
        self.family
    }
}

/// A verified local NIC capability is an input, not a policy inferred from
/// the AP or from a MAC address. The firmware field uses inverted polarity.
/// No HE or EHT capabilities are advertised by this current body builder.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum NicAckCapability {
    Supported,
    Unsupported,
}

/// Syntactic IEEE 802.11 AID bound (already masked by wifi-core). Constructing
/// this value is NOT proof an AP accepted association or authorized a port.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct AssociationId(u16);

impl AssociationId {
    pub(super) fn new(aid: u16) -> Result<Self, Error> {
        if (1..=2007).contains(&aid) {
            Ok(Self(aid))
        } else {
            Err(Error::InvalidAssociationId)
        }
    }

    pub(super) fn value(self) -> u16 {
        self.0
    }
}

/// Pure wire bodies for a single BSS station. The later runtime must prove
/// context ownership, obtain the local MAC from the same NVM/device, match
/// firmware command replies and use the accepted association response. This
/// plan cannot authorize data traffic; the protected port remains governed by
/// existing host authentication/key state.
pub(super) struct ManagedMacPlan<'a> {
    _pin: PinnedApi77<'a>,
    mac_id: u8,
    local_mac: [u8; 6],
    nic_ack: NicAckCapability,
}

impl<'a> ManagedMacPlan<'a> {
    pub(super) fn new(
        pin: PinnedApi77<'a>,
        mac_id: u8,
        local_mac: [u8; 6],
        nic_ack: NicAckCapability,
    ) -> Result<Self, Error> {
        // MLD uses the MAC ID alone, without the legacy color byte. Driver
        // MAC contexts 0..3 exclude the auxiliary index 4.
        if mac_id >= MAC_CONTEXT_COUNT {
            return Err(Error::InvalidMacContext);
        }
        if local_mac[0] & 1 != 0 || local_mac == [0; 6] || local_mac == RESERVED_FACTORY_MAC {
            return Err(Error::InvalidLocalMac);
        }
        Ok(Self {
            _pin: pin,
            mac_id,
            local_mac,
            nic_ack,
        })
    }

    /// Identity already validated by the pinned managed-MAC plan. A sibling
    /// link serializer must reuse this ID and address rather than accept
    /// a conflicting, independently supplied MAC identity.
    pub(super) fn identity(&self) -> (u8, [u8; 6]) {
        (self.mac_id, self.local_mac)
    }

    /// ADD always starts unassociated. It cannot carry an AID or announce an
    /// already authorized client. A later transport must await its ACK.
    pub(super) fn add_unassociated(&self) -> [u8; MAC_BYTES] {
        self.station_body(ACTION_ADD, None)
    }

    /// A later runtime can use this only after its existing station logic
    /// accepts the association response for the matching AP. IEEE association
    /// is distinct from WPA authentication/key installation or DHCP/HTTPS.
    /// This body deliberately models the pre-authorized/controlled-port-closed
    /// phase. The four pinned images support COEX_HIGH_PRIO; Linux sets this
    /// bit during preauthorization. No authorized-port body is exposed here.
    pub(super) fn modify_associated_pending_port(&self, aid: AssociationId) -> [u8; MAC_BYTES] {
        self.station_body(ACTION_MODIFY, Some(aid))
    }

    /// Disassociation clears the AID, association flag and coex policy.
    pub(super) fn modify_unassociated(&self) -> [u8; MAC_BYTES] {
        self.station_body(ACTION_MODIFY, None)
    }

    /// Linux and OpenBSD both remove the context with only ID and ACTION.
    /// A future runtime must remove dependent links/stations first.
    pub(super) fn removal(&self) -> [u8; MAC_BYTES] {
        self.header(ACTION_REMOVE)
    }

    fn header(&self, action: u32) -> [u8; MAC_BYTES] {
        let mut body = [0; MAC_BYTES];
        body[..4].copy_from_slice(&u32::from(self.mac_id).to_le_bytes());
        body[4..8].copy_from_slice(&action.to_le_bytes());
        body
    }

    fn station_body(&self, action: u32, aid: Option<AssociationId>) -> [u8; MAC_BYTES] {
        let mut body = self.header(action);
        body[8..12].copy_from_slice(&BSS_STA_MAC_TYPE.to_le_bytes());
        body[12..18].copy_from_slice(&self.local_mac);
        let filters = FILTER_ACCEPT_GRP | if aid.is_none() { FILTER_ACCEPT_BEACON } else { 0 };
        body[20..24].copy_from_slice(&filters.to_le_bytes());
        // All version-dependent HE/EHT/MLD extension fields remain zero.
        let nic_not_ack_enabled = u32::from(self.nic_ack == NicAckCapability::Unsupported);
        body[32..36].copy_from_slice(&nic_not_ack_enabled.to_le_bytes());
        if let Some(aid) = aid {
            body[36] = 1; // client.is_assoc
            body[40..42].copy_from_slice(&aid.0.to_le_bytes());
            body[44..46].copy_from_slice(&COEX_HIGH_PRIORITY_ENABLE.to_le_bytes());
        }
        body
    }
}
