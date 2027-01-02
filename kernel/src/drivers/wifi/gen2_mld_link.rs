//! Pinned Intel API 77 MLD LINK_CONFIG v1 bodies, single legacy BSS link.
//!
//! Linux v6.15 mvm/link.c explicitly defaults absent LINK_CONFIG version
//! metadata to v1. The four exact MLD MAC pins have this absence and advertise
//! four links. OpenBSD iwx's LINK_CONFIG structure independently matches the
//! 208-byte layout. No firmware command submission or device state change.

use super::{command::CommandId, mld_mac::ManagedMacPlan, phy::SurveyPlan};

pub(super) const LINK_CONFIG: CommandId = CommandId {
    opcode: 0x09,
    group: 3,
    version: 0,
};

const LINK_BYTES: usize = 208;
const LINK_COUNT: u8 = 4;
const ACTION_ADD: u32 = 1;
const ACTION_MODIFY: u32 = 2;
const ACTION_REMOVE: u32 = 3;
const INVALID_PHY: u32 = u32::MAX;
const MODIFY_ACTIVE: u32 = 1 << 0;
const MODIFY_RATES: u32 = 1 << 1;
const MODIFY_PROTECTION: u32 = 1 << 2;
const MODIFY_BEACON_TIMING: u32 = 1 << 4;
const ERP_CTS_PROTECT: u32 = 1 << 0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    InvalidLinkId,
    InvalidRateSet,
    UnsupportedRate(u8),
    DuplicateRate(u8),
    MissingBasicRate,
    InvalidLegacyOptions,
    InvalidBeaconTiming,
}

/// Inputs from the validated legacy BSS description. 5 GHz has no CCK or
/// ERP protection and uses the short slot; 2.4 GHz values are explicit.
/// QoS/HT/VHT/HE/EHT and multi-BSSID/MLD options are not in this profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct LegacyOptions {
    pub(super) short_preamble: bool,
    pub(super) short_slot: bool,
    pub(super) erp_cts_protection: bool,
}

#[derive(Clone, Copy)]
struct AckRates {
    cck: u8,
    ofdm: u8,
}

/// Convert the unique supported-rate octets (including basic-rate bit 7)
/// already selected by wifi-core into Intel's response-rate masks. This is
/// the layout-specific Linux v6.15 iwl_mvm_ack_rates mapping, including lower
/// mandatory response rates. It is not an AP selection or TX rate policy.
fn ack_rates(channel: u8, rates: &[u8]) -> Result<AckRates, Error> {
    if rates.is_empty() || rates.len() > 12 {
        return Err(Error::InvalidRateSet);
    }
    let mut present = 0u16;
    let mut basic_cck = 0u8;
    let mut basic_ofdm = 0u8;
    for &rate in rates {
        let code = rate & 0x7f;
        let index = match code {
            2 => 0,
            4 => 1,
            11 => 2,
            22 => 3,
            12 => 4,
            18 => 5,
            24 => 6,
            36 => 7,
            48 => 8,
            72 => 9,
            96 => 10,
            108 => 11,
            _ => return Err(Error::UnsupportedRate(code)),
        };
        if channel > 14 && index < 4 {
            return Err(Error::UnsupportedRate(code));
        }
        let bit = 1u16 << index;
        if present & bit != 0 {
            return Err(Error::DuplicateRate(code));
        }
        present |= bit;
        if rate & 0x80 != 0 {
            if index < 4 {
                basic_cck |= 1 << index;
            } else {
                basic_ofdm |= 1 << (index - 4);
            }
        }
    }
    if basic_cck == 0 && basic_ofdm == 0 {
        return Err(Error::MissingBasicRate);
    }

    // Linux always includes 1 Mbps CCK and 6 Mbps OFDM. Any mandatory
    // rates below the lowest present basic rate in the same modulation
    // are also included. No CCK rate is used on 5 GHz; the Linux command
    // still populates its unused CCK mask.
    let mut cck = basic_cck | 1;
    let mut ofdm = basic_ofdm | 1;
    let lowest_cck = basic_cck.trailing_zeros();
    let lowest_ofdm = basic_ofdm.trailing_zeros();
    for index in [1u32, 2, 3] {
        if index < lowest_cck {
            cck |= 1 << index;
        }
    }
    for index in [2u32, 4] {
        if index < lowest_ofdm {
            ofdm |= 1 << index;
        }
    }
    Ok(AckRates { cck, ofdm })
}

/// Parsed beacon timing. It is only serialized after an accepted association
/// and a matching beacon has established the timing; this type checks bounds,
/// not that the timing is actually fresh or from the intended BSS.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct BeaconTiming {
    beacon_tu: u32,
    dtim_tu: u32,
}

impl BeaconTiming {
    pub(super) fn new(beacon_interval_tu: u16, dtim_period: u8) -> Result<Self, Error> {
        if beacon_interval_tu == 0 || dtim_period == 0 {
            return Err(Error::InvalidBeaconTiming);
        }
        let beacon_tu = u32::from(beacon_interval_tu);
        Ok(Self {
            beacon_tu,
            dtim_tu: beacon_tu * u32::from(dtim_period),
        })
    }
}

/// A single-link body plan tied to the existing full-image-pinned managed
/// MAC and validated 20 MHz PHY survey plan. The caller must additionally
/// prove both represent the current physical session and that active
/// channel use is permitted, and wait for every hardware ACK in later use.
/// Constructing this plan never changes the hardware or data-port state.
pub(super) struct LinkPlan<'m, 'fw> {
    mac: &'m ManagedMacPlan<'fw>,
    phy: SurveyPlan,
    link_id: u8,
    rates: AckRates,
    options: LegacyOptions,
}

impl<'m, 'fw> LinkPlan<'m, 'fw> {
    pub(super) fn new(
        mac: &'m ManagedMacPlan<'fw>,
        phy: SurveyPlan,
        link_id: u8,
        rates: &[u8],
        options: LegacyOptions,
    ) -> Result<Self, Error> {
        if link_id >= LINK_COUNT {
            return Err(Error::InvalidLinkId);
        }
        let (_, channel) = phy.identity();
        if channel > 14
            && (options.short_preamble || !options.short_slot || options.erp_cts_protection)
        {
            return Err(Error::InvalidLegacyOptions);
        }
        Ok(Self {
            mac,
            phy,
            link_id,
            rates: ack_rates(channel, rates)?,
            options,
        })
    }

    /// The peer serializer is tied to this same link ID and validated local
    /// address, rather than accepting a conflicting separate identity.
    pub(super) fn identity(&self) -> (u8, [u8; 6]) {
        (self.link_id, self.mac.identity().1)
    }

    pub(super) fn mac_plan(&self) -> &ManagedMacPlan<'fw> {
        self.mac
    }

    pub(super) fn phy_plan(&self) -> SurveyPlan {
        self.phy
    }

    /// Linux adds the link before binding a PHY. No active bit or modification
    /// mask is set, and PHY_INVALID is the documented placeholder.
    pub(super) fn add_inactive(&self) -> [u8; LINK_BYTES] {
        self.common(ACTION_ADD, INVALID_PHY)
    }

    /// Linux v6.15 iwl_mvm_mld_assign_vif_chanctx sends the PHY identity
    /// first with zero modification mask and active=false; its ACK must
    /// precede the subsequent ACTIVE|RATES modification.
    pub(super) fn bind_phy(&self) -> [u8; LINK_BYTES] {
        self.modify(0, false)
    }

    /// Bind the already-ACKed PHY and configure the response rates when
    /// activating, as in OpenBSD's initial MLD link setup. No station or
    /// transmission is created by these bytes.
    pub(super) fn activate(&self) -> [u8; LINK_BYTES] {
        self.modify(MODIFY_ACTIVE | MODIFY_RATES, true)
    }

    /// Rate/protection/beacon update for the already-active legacy link,
    /// after a genuine association response and matching beacon. No QoS
    /// modification is requested by this non-QoS profile.
    pub(super) fn associated_timing(&self, timing: BeaconTiming) -> [u8; LINK_BYTES] {
        let mut body = self.modify(
            MODIFY_RATES | MODIFY_PROTECTION | MODIFY_BEACON_TIMING,
            true,
        );
        put32(&mut body, 136, timing.beacon_tu);
        put32(&mut body, 140, timing.dtim_tu);
        body
    }

    /// A later runtime must remove the peer and stop session protection
    /// before deactivation, and must await its ACK before link removal.
    pub(super) fn deactivate(&self) -> [u8; LINK_BYTES] {
        self.modify(MODIFY_ACTIVE, false)
    }

    /// Linux's removal of the now-inactive link uses only action/link ID,
    /// spec_link_id=0 and the invalid PHY sentinel. Other fields are zero.
    pub(super) fn removal(&self) -> [u8; LINK_BYTES] {
        let mut body = [0; LINK_BYTES];
        put32(&mut body, 0, ACTION_REMOVE);
        put32(&mut body, 4, u32::from(self.link_id));
        put32(&mut body, 12, INVALID_PHY);
        body
    }

    fn common(&self, action: u32, phy: u32) -> [u8; LINK_BYTES] {
        let mut body = [0; LINK_BYTES];
        let (mac_id, addr) = self.mac.identity();
        put32(&mut body, 0, action);
        put32(&mut body, 4, u32::from(self.link_id));
        put32(&mut body, 8, u32::from(mac_id));
        put32(&mut body, 12, phy);
        body[16..22].copy_from_slice(&addr);
        // Always one LMAC (listen_lmac=0), single non-MLD link
        // (spec_link_id=0). All reserved and HE/EHT fields stay zero.
        body
    }

    fn modify(&self, mask: u32, active: bool) -> [u8; LINK_BYTES] {
        let mut body = self.common(ACTION_MODIFY, u32::from(self.phy.identity().0.id));
        put32(&mut body, 24, mask);
        put32(&mut body, 28, u32::from(active));
        put32(&mut body, 36, u32::from(self.rates.cck));
        put32(&mut body, 40, u32::from(self.rates.ofdm));
        put32(&mut body, 44, u32::from(self.options.short_preamble));
        put32(&mut body, 48, u32::from(self.options.short_slot));
        if self.options.erp_cts_protection {
            put32(&mut body, 52, ERP_CTS_PROTECT);
        }
        body
    }
}

fn put32(body: &mut [u8], offset: usize, value: u32) {
    body[offset..offset+4].copy_from_slice(&value.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_linux_ack_rate_masks_cover_each_legacy_basic_rate() {
        for (rate, expected) in [(2,1),(4,3),(11,7),(22,15)] {
            let masks=ack_rates(1,&[rate|0x80]).unwrap();
            assert_eq!(masks.cck,expected);
            assert_eq!(masks.ofdm,0x15);
        }
        for (rate,expected) in [
            (12,1),(18,3),(24,5),(36,0x0d),
            (48,0x15),(72,0x35),(96,0x55),(108,0x95),
        ] {
            let masks=ack_rates(36,&[rate|0x80]).unwrap();
            assert_eq!(masks.cck,0x0f);
            assert_eq!(masks.ofdm,expected);
        }
        let masks=ack_rates(1,&[0x82,0x84,0x8b,0x96,0x8c,0x92,
            0x98,0xa4,0xb0,0xc8,0xe0,0xec]).unwrap();
        assert_eq!((masks.cck,masks.ofdm),(0x0f,0xff));
    }

    #[test]
    fn rejects_noncanonical_rate_sets_independent_of_firmware() {
        for (rates,error) in [
            (&[][..],Error::InvalidRateSet),
            (&[0x82;13][..],Error::InvalidRateSet),
            (&[2,4,12][..],Error::MissingBasicRate),
            (&[0x82,2][..],Error::DuplicateRate(2)),
            (&[0][..],Error::UnsupportedRate(0)),
        ] {
            assert_eq!(ack_rates(1,rates).err(),Some(error));
        }
        assert_eq!(ack_rates(36,&[0x82,0x8c]).err(),Some(Error::UnsupportedRate(2)));
    }
}
