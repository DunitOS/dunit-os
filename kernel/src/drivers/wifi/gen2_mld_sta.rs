//! Pinned Intel API 77 MLD STA_CONFIG v1 peer serializer (one BSS link).
//!
//! Linux v6.15 mvm/mld-sta.c uses the 96-byte v1 structure; OpenBSD iwx
//! explicitly selects this shorter v1 body for an absent version record.
//! The four exact image pins advertise 15 stations and lack explicit
//! per-station MFP support. No hardware commands, keys or port authorization.

use super::{
    command::CommandId,
    mld_link::LinkPlan,
    mld_mac::AssociationId,
};

pub(super) const STA_CONFIG: CommandId = CommandId {
    opcode: 0x0a,
    group: 3,
    version: 0,
};

pub(super) const STA_REMOVE: CommandId = CommandId {
    opcode: 0x0c,
    group: 3,
    version: 0,
};

const STA_BYTES: usize = 96;
const STA_REMOVE_BYTES: usize = 4;
const STA_COUNT: u8 = 15;
const STATION_TYPE_PEER: u32 = 0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    InvalidStationId,
    InvalidPeer,
}

/// A legacy BSS AP peer tied to the pinned MAC/link context. No MFP,
/// multi-link, HT/VHT/HE/EHT, A-MPDU, QoS/UAPSD or internal-station feature
/// is selected. This matches the existing wifi-core no-PMF legacy profile.
pub(super) struct PeerPlan<'l, 'm, 'fw> {
    link: &'l LinkPlan<'m, 'fw>,
    sta_id: u8,
    bssid: [u8; 6],
}

impl<'l, 'm, 'fw> PeerPlan<'l, 'm, 'fw> {
    pub(super) fn new(
        link: &'l LinkPlan<'m, 'fw>,
        sta_id: u8,
        bssid: [u8; 6],
    ) -> Result<Self, Error> {
        if sta_id >= STA_COUNT {
            return Err(Error::InvalidStationId);
        }
        if bssid[0] & 1 != 0 || bssid == [0; 6] || bssid == link.identity().1 {
            return Err(Error::InvalidPeer);
        }
        Ok(Self { link, sta_id, bssid })
    }

    pub(super) fn link_plan(&self) -> &LinkPlan<'m, 'fw> {
        self.link
    }

    pub(super) fn identity(&self) -> (u8, [u8; 6]) {
        (self.sta_id, self.bssid)
    }

    /// Firmware peer configuration before association: AID=0 and no
    /// security/authentication state changes. Later runtime must own the
    /// unallocated station ID, use the same selected BSS and wait for ACK.
    pub(super) fn configure_unassociated(&self) -> [u8; STA_BYTES] {
        self.configuration(None)
    }

    /// After an accepted AP association response, update the same peer
    /// with the validated AID. This does not open the controlled data port.
    pub(super) fn configure_associated(&self, aid: AssociationId) -> [u8; STA_BYTES] {
        self.configuration(Some(aid))
    }

    /// Later runtime must stop and retire the peer TX/RX ownership first.
    pub(super) fn removal(&self) -> [u8; STA_REMOVE_BYTES] {
        u32::from(self.sta_id).to_le_bytes()
    }

    fn configuration(&self, aid: Option<AssociationId>) -> [u8; STA_BYTES] {
        let mut body = [0; STA_BYTES];
        body[..4].copy_from_slice(&u32::from(self.sta_id).to_le_bytes());
        body[4..8].copy_from_slice(&u32::from(self.link.identity().0).to_le_bytes());
        // A non-MLD AP has the same peer MLD and link address; both pads zero.
        body[8..14].copy_from_slice(&self.bssid);
        body[16..22].copy_from_slice(&self.bssid);
        body[24..28].copy_from_slice(&STATION_TYPE_PEER.to_le_bytes());
        if let Some(aid) = aid {
            body[28..32].copy_from_slice(&u32::from(aid.value()).to_le_bytes());
        }
        // No beamforming/MFP/aggregation/HE/UAPSD/HTC or PPE capabilities.
        body
    }
}
