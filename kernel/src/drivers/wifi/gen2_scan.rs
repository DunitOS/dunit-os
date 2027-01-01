//! Intel Gen2 API 77 regulatory response and one-shot passive UMAC scan.
//!
//! The wire layouts follow Linux iwlwifi fw/api/{nvm-reg,scan}.h and
//! mvm/scan.c. This diagnostic uses passive 2.4 and 5 GHz only. NVM and the firmware's
//! current regulatory channel map must both mark a channel valid.

use super::{command::CommandId, nvm::{Info,CHANNELS_22000}};

pub(super) const MCC_UPDATE: CommandId = CommandId {
    opcode: 0xc8,
    group: 0,
    version: 0,
};
pub(super) const SCAN_CONFIG: CommandId = CommandId {
    opcode: 0x0c,
    group: 1,
    version: 0,
};
pub(super) const SCAN_REQUEST: CommandId = CommandId {
    opcode: 0x0d,
    group: 1,
    version: 0,
};
pub(super) const SCAN_COMPLETE: (u8, u8) = (0, 0x0f);

// Linux requests the current firmware profile with MCC "ZZ" and source 0x10.
pub(super) const MCC_GET_CURRENT: [u8; 28] = {
    let mut body = [0; 28];
    body[0] = b'Z';
    body[1] = b'Z';
    body[2] = 0x10;
    body
};

const MCC_HEADER_BYTES: usize = 20;
const MAX_MCC_CHANNELS: usize = 110;
const CHANNEL_VALID: u8 = 1;
const CHANNEL_CAPACITY: usize = CHANNELS_22000.len();
const CHANNEL_ENTRY_BYTES: usize = 8;
const SCAN_CHANNEL_SLOTS: usize = 67;
const SCAN_COMPLETE_BYTES: usize = 16;

const GENERAL_OFFSET: usize = 8;
const CHANNELS_OFFSET: usize = GENERAL_OFFSET + 36;
const SCHEDULE_OFFSET: usize = CHANNELS_OFFSET + 4 + SCAN_CHANNEL_SLOTS * CHANNEL_ENTRY_BYTES;
const PROBE_OFFSET: usize = SCHEDULE_OFFSET + 12;
const PROBE_BUFFER_OFFSET: usize = 20;
const REQUEST_BYTES: usize = PROBE_OFFSET + 1344;
const PRIORITY: u32 = 6;
const PASS_ALL: u16 = 1 << 1;
const ADAPTIVE_DWELL: u16 = 1 << 7;
const FORCE_PASSIVE: u16 = 1 << 11;
const ENABLE_CHAN_ORDER: u8 = 1 << 5;
const BAND_2GHZ: u8 = 1;
const BAND_5GHZ: u8 = 0;

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Error {
    LarDisabled,
    MccLength(usize),
    MccStatus(u32),
    MccCountry([u8; 2]),
    MccChannelCount(u32),
    NoChannels,
    CompletionLength(usize),
    CompletionStatus(u8),
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Domain {
    pub(super) alpha2: [u8; 2],
    channels: [u8; CHANNEL_CAPACITY],
    count: usize,
}

impl Domain {
    pub(super) fn channels(&self) -> &[u8] {
        &self.channels[..self.count]
    }
    pub(super) fn has_5ghz(&self)->bool{self.channels().iter().any(|&c|c>14)}
}

pub(super) fn parse_domain(nvm: &Info, payload: &[u8]) -> Result<Domain, Error> {
    if !nvm.lar_enabled {
        return Err(Error::LarDisabled);
    }
    // API 77 advertises MCC response v5, which uses the v4 header layout.
    let (header, flags) = payload
        .split_at_checked(MCC_HEADER_BYTES)
        .ok_or(Error::MccLength(payload.len()))?;
    let status = le32(header);
    if !matches!(status, 0 | 1) {
        return Err(Error::MccStatus(status));
    }
    let count = le32(&header[16..]);
    if count as usize > MAX_MCC_CHANNELS {
        return Err(Error::MccChannelCount(count));
    }
    if flags.len() != count as usize * 4 {
        return Err(Error::MccLength(payload.len()));
    }
    let alpha2 = [header[5], header[4]];
    // A firmware world profile may be encoded as MCC 0x0000.
    let alpha2 = if alpha2 == [0; 2] { *b"00" } else { alpha2 };
    if alpha2 != *b"00" && !alpha2.iter().all(u8::is_ascii_uppercase) {
        return Err(Error::MccCountry(alpha2));
    }

    let mut domain = Domain {
        alpha2,
        channels: [0; CHANNEL_CAPACITY],
        count: 0,
    };
    for (slot,channel,_) in nvm.nvm_channel_slots() {
        // Preserve the original table position. MCC may be shorter than
        // NVM or contain sparse invalid slots; neither authorizes a scan.
        if slot < count as usize && flags[slot * 4] & CHANNEL_VALID != 0 {
            domain.channels[domain.count] = channel;
            domain.count += 1;
        }
    }
    if domain.count == 0 {
        return Err(Error::NoChannels);
    }
    Ok(domain)
}

pub(super) fn config_body(tx_mask: u8, rx_mask: u8) -> [u8; 12] {
    let mut body = [0; 12];
    body[4..8].copy_from_slice(&u32::from(tx_mask).to_le_bytes());
    body[8..12].copy_from_slice(&u32::from(rx_mask).to_le_bytes());
    body
}

pub(super) fn request_body(uid: u32, domain: &Domain, mac: [u8; 6]) -> [u8; REQUEST_BYTES] {
    let mut body = [0; REQUEST_BYTES];
    body[..4].copy_from_slice(&uid.to_le_bytes());
    body[4..8].copy_from_slice(&PRIORITY.to_le_bytes());

    let general = &mut body[GENERAL_OFFSET..CHANNELS_OFFSET];
    general[..2].copy_from_slice(&(PASS_ALL | ADAPTIVE_DWELL | FORCE_PASSIVE).to_le_bytes());
    general[4..6].fill(10); // Active dwell defaults per LMAC.
    general[6..9].copy_from_slice(&[2, 8, 10]); // Adaptive dwell AP defaults.
    general[10..12].copy_from_slice(&300u16.to_le_bytes()); // Adaptive budget in TUs.
    general[28..32].copy_from_slice(&PRIORITY.to_le_bytes());
    general[32..34].fill(110); // Passive dwell in TUs.

    let channel_params = &mut body[CHANNELS_OFFSET..SCHEDULE_OFFSET];
    channel_params[..4].copy_from_slice(&[ENABLE_CHAN_ORDER, domain.count as u8, 10, 2]);
    for (entry, &channel) in channel_params[4..]
        .chunks_exact_mut(CHANNEL_ENTRY_BYTES)
        .zip(domain.channels())
    {
        // Versions 14–16 encode the band in the second byte after flags.
        let band = if channel<=14{BAND_2GHZ}else{BAND_5GHZ};
        entry[4..8].copy_from_slice(&[channel, band, 1, 0]);
    }

    body[SCHEDULE_OFFSET + 2] = 1; // First and only schedule iteration.
    write_probe_template(&mut body[PROBE_OFFSET..], mac,domain.has_5ghz());
    body
}

fn write_probe_template(probe: &mut [u8], mac: [u8; 6],has_5ghz:bool) {
    const HEADER_AND_SSID: u16 = 26;
    const RATES: [u8; 6] = [1, 4, 2, 4, 11, 22];
    const OFDM_RATES: [u8;10]=[1,8,12,18,24,36,48,72,96,108];

    // The scan ABI includes a probe template even with FORCE_PASSIVE set.
    // The template has a wildcard SSID and the directed SSID arrays stay empty.
    probe[2..4].copy_from_slice(&HEADER_AND_SSID.to_le_bytes());
    probe[4..6].copy_from_slice(&HEADER_AND_SSID.to_le_bytes());
    probe[6..8].copy_from_slice(&(RATES.len() as u16).to_le_bytes());
    let end = HEADER_AND_SSID + RATES.len() as u16;
    probe[8..10].copy_from_slice(&end.to_le_bytes());
    let last=if has_5ghz{
        probe[10..12].copy_from_slice(&(OFDM_RATES.len() as u16).to_le_bytes());
        end+OFDM_RATES.len() as u16
    }else{end};
    for offset in [12,16]{probe[offset..offset+2].copy_from_slice(&last.to_le_bytes());}
    let frame = &mut probe[PROBE_BUFFER_OFFSET..];
    frame[0] = 0x40; // 802.11 Probe Request.
    frame[4..10].fill(0xff); // DA.
    frame[10..16].copy_from_slice(&mac); // SA.
    frame[16..22].fill(0xff); // BSSID.
    frame[usize::from(HEADER_AND_SSID)..usize::from(end)].copy_from_slice(&RATES);
    if has_5ghz{frame[usize::from(end)..usize::from(last)].copy_from_slice(&OFDM_RATES);}
}

pub(super) fn parse_completion(uid: u32, payload: &[u8]) -> Result<bool, Error> {
    if payload.len() != SCAN_COMPLETE_BYTES {
        return Err(Error::CompletionLength(payload.len()));
    }
    if le32(payload) != uid {
        return Ok(false);
    }
    match payload[6] {
        1 => Ok(true),
        status => Err(Error::CompletionStatus(status)),
    }
}

fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

#[cfg(test)]
mod tests {
    use super::super::nvm;
    use super::*;

    fn nvm_info(lar_enabled: bool, sku: u8) -> Info {
        let mut data = [0; nvm::MAX_INFO_BYTES];
        data[8] = sku;
        data[20] = u8::from(lar_enabled);
        data[24] = 4;
        for slot in [0, 5, 13, 14] {
            data[28 + slot * 4] = 1;
        }
        nvm::parse_info(&data, true, true).unwrap()
    }

    fn mcc() -> [u8; 80] {
        let mut payload = [0; 80];
        payload[4..6].copy_from_slice(b"SU");
        payload[16] = 15;
        for slot in [0, 1, 5, 14] {
            payload[20 + slot * 4] = 1;
        }
        payload
    }

    #[test]
    fn accepts_only_the_intersection_of_current_domain_and_2ghz_nvm() {
        let nvm = nvm_info(true, 1);
        let mut payload = mcc();
        let domain = parse_domain(&nvm, &payload).unwrap();
        assert_eq!(domain.alpha2, *b"US");
        assert_eq!(domain.channels(), [1, 6]);

        payload[0] = 1; // Same channel profile is usable with a complete map.
        payload[4..6].fill(0);
        payload[16] = 2;
        let domain = parse_domain(&nvm, &payload[..28]).unwrap();
        assert_eq!(domain.alpha2, *b"00");
        assert_eq!(domain.channels(), [1]);
    }

    #[test]
    fn rejects_incomplete_unapproved_or_empty_regulatory_maps() {
        let nvm = nvm_info(true, 1);
        let mut payload = mcc();
        assert_eq!(
            parse_domain(&nvm, &payload[..19]),
            Err(Error::MccLength(19))
        );
        assert_eq!(
            parse_domain(&nvm, &payload[..79]),
            Err(Error::MccLength(79))
        );
        assert_eq!(
            parse_domain(&nvm_info(false, 1), &payload),
            Err(Error::LarDisabled)
        );
        assert_eq!(
            parse_domain(&nvm_info(true, 0), &payload),
            Err(Error::NoChannels)
        );

        payload[0] = 4;
        assert_eq!(parse_domain(&nvm, &payload), Err(Error::MccStatus(4)));
        payload[0] = 0;
        payload[5] = b'u';
        assert_eq!(parse_domain(&nvm, &payload), Err(Error::MccCountry(*b"uS")));
        payload[5] = b'U';
        payload[16..20].fill(0xff);
        assert_eq!(
            parse_domain(&nvm, &payload),
            Err(Error::MccChannelCount(u32::MAX))
        );
        payload[16] = 15;
        payload[17..].fill(0);
        assert_eq!(parse_domain(&nvm, &payload), Err(Error::NoChannels));
    }

    #[test]
    fn encodes_passive_channels_and_a_one_shot_schedule() {
        let domain = parse_domain(&nvm_info(true, 1), &mcc()).unwrap();
        let mac = [0x02, 0x34, 0x56, 0x78, 0x9a, 0xbc];
        let body = request_body(0x1234, &domain, mac);
        assert_eq!(SCAN_CONFIG.opcode, 0x0c);
        assert_eq!(SCAN_REQUEST.opcode, 0x0d);
        assert_eq!(MCC_UPDATE.opcode, 0xc8);
        assert_eq!(SCAN_COMPLETE, (0, 0x0f));
        assert_eq!(&MCC_GET_CURRENT[..4], b"ZZ\x10\x00");
        assert_eq!(MCC_GET_CURRENT[4..], [0; 24]);
        assert_eq!(config_body(1, 3), [0, 0, 0, 0, 1, 0, 0, 0, 3, 0, 0, 0]);
        assert_eq!(body.len(), 1940);
        assert_eq!(
            body[..20],
            [0x34, 0x12, 0, 0, 6, 0, 0, 0, 0x82, 8, 0, 0, 10, 10, 2, 8, 10, 0, 44, 1]
        );
        assert_eq!(body[36..44], [6, 0, 0, 0, 110, 110, 0, 0]);
        assert_eq!(
            body[44..64],
            [32, 2, 10, 2, 0, 0, 0, 0, 1, 1, 1, 0, 0, 0, 0, 0, 6, 1, 1, 0]
        );
        assert!(body[64..584].iter().all(|&byte| byte == 0));
        assert_eq!(body[584..596], [0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(
            body[596..616],
            [0, 0, 26, 0, 26, 0, 6, 0, 32, 0, 0, 0, 32, 0, 0, 0, 32, 0, 0, 0]
        );
        assert_eq!(body[616..620], [0x40, 0, 0, 0]);
        assert_eq!(body[620..626], [0xff; 6]);
        assert_eq!(body[626..632], mac);
        assert_eq!(body[632..638], [0xff; 6]);
        assert_eq!(body[638..648], [0, 0, 0, 0, 1, 4, 2, 4, 11, 22]);
        assert!(body[648..].iter().all(|&byte| byte == 0));
    }

    #[test]
    fn sparse_mcc_slots_keep_5ghz_channel_positions() {
        let mut data=[0;nvm::MAX_INFO_BYTES];data[8]=3;data[20]=1;data[24]=6;
        for slot in [0,5,14,38,43,50]{data[28+slot*4]=1;}
        let info=nvm::parse_info(&data,true,true).unwrap();
        let mut payload=[0;20+110*4];payload[4..6].copy_from_slice(b"SU");payload[16]=110;
        for slot in [1,5,14,38,42,43,51,109]{payload[20+slot*4]=1;}
        let domain=parse_domain(&info,&payload).unwrap();
        assert_eq!(domain.channels(),[6,36,132,153]);
        assert!(domain.has_5ghz());
        let body=request_body(7,&domain,[2,1,2,3,4,5]);
        assert_eq!(&body[48..80],&[0,0,0,0,6,1,1,0,0,0,0,0,36,0,1,0,0,0,0,0,132,0,1,0,0,0,0,0,153,0,1,0]);
        assert_ne!(u16::from_le_bytes([body[8],body[9]])&FORCE_PASSIVE,0);
        assert!(body[80..584].iter().all(|&b|b==0));
        assert_eq!(&body[596..616],&[0,0,26,0,26,0,6,0,32,0,10,0,42,0,0,0,42,0,0,0]);
        assert_eq!(&body[648..658],&[1,8,12,18,24,36,48,72,96,108]);
        assert!(body[658..].iter().all(|&b|b==0));

        // A shorter MCC may not authorize a valid NVM channel beyond it.
        payload[16]=15;
        assert_eq!(parse_domain(&info,&payload[..20+15*4]).unwrap().channels(),[6,36]);
    }

    #[test]
    fn five_ghz_only_and_full_factory_table_exclude_future_slots() {
        let mut data=[0;nvm::MAX_INFO_BYTES];data[8]=2;data[20]=1;data[24]=110;
        for i in 0..110{data[28+4*i]=1;}
        let mut payload=[0;20+110*4];payload[4..6].copy_from_slice(b"SU");payload[16]=110;
        for i in 0..110{payload[20+4*i]=1;}
        let info=nvm::parse_info(&data,true,true).unwrap();
        let domain=parse_domain(&info,&payload).unwrap();
        assert_eq!(domain.channels(),&CHANNELS_22000[14..]);
        data[8]=3;
        let info=nvm::parse_info(&data,true,true).unwrap();
        let domain=parse_domain(&info,&payload).unwrap();
        assert_eq!(domain.channels(),&CHANNELS_22000);
        assert_eq!(request_body(0,&domain,[2,0,0,0,0,1])[45],51);
    }

    #[test]
    fn matches_scan_uid_and_requires_successful_completion() {
        let mut payload = [0; 16];
        payload[..4].copy_from_slice(&5u32.to_le_bytes());
        assert_eq!(
            parse_completion(5, &payload[..15]),
            Err(Error::CompletionLength(15))
        );
        payload[6] = 1;
        assert_eq!(parse_completion(4, &payload), Ok(false));
        assert_eq!(parse_completion(5, &payload), Ok(true));
        payload[6] = 2;
        assert_eq!(
            parse_completion(5, &payload),
            Err(Error::CompletionStatus(2))
        );
    }
}
