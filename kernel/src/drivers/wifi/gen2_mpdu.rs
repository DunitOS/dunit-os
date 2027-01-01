//! Receive decoding for the Intel Gen2 API 77 REPLY_RX_MPDU_CMD notification.
//!
//! Linux `fw/api/rx.h` and `mvm/rxmq.c` use the 48-byte descriptor for
//! pre-AX210 devices, including when the firmware advertises notification v4.

pub(super) const MPDU_NOTIFICATION: (u8, u8) = (0x00, 0xc1); // Group, opcode.

const DESCRIPTOR_BYTES: usize = 48;
const CRC_OK: u8 = 1 << 0;
const OVERRUN_OK: u8 = 1 << 1;
const STATUS_OK: u8 = CRC_OK | OVERRUN_OK;
const MIC_CRC_LEN_MASK: u8 = 0xf0;
const PAD: u8 = 1 << 5;
const AMSDU: u8 = 1 << 6;

const FRAME_CONTROL_KIND: u16 = 0x00ff;
const BEACON: u16 = 0x0080;
const PROBE_RESPONSE: u16 = 0x0050;
const HEADER_BYTES: usize = 24;
const FIXED_PARAMETERS_BYTES: usize = 12;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Sighting {
    pub(super) bssid: [u8; 6],
    pub(super) channel: u8,
    pub(super) signal_dbm: Option<i16>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    DescriptorLength,
    MpduLength,
}

/// One validated, unprotected receive MPDU. Firmware padding and the optional
/// four-byte FCS are not included. The caller must enforce channel/AP ownership.
pub(super) struct OpenMpdu<'a> {
    pub(super) header: &'a [u8],
    pub(super) body: &'a [u8],
    pub(super) channel: u8,
    pub(super) signal_dbm: Option<i16>,
}
const STATUS_SECURITY: u32 = (7 << 8) | (1 << 11);
const HEADER_LENGTH_MASK: u8 = 0x1f;
const MORE_FRAG: u16 = 1 << 10;
const PROTECTED: u16 = 1 << 14;
const ORDER: u16 = 1 << 15;
const DIRECTION: u16 = 3 << 8;
const FROM_DS: u16 = 2 << 8;
const DATA: u16 = 0x0008;
const QOS_DATA: u16 = 0x0088;
const AUTH: u16 = 0x00b0;
const ASSOC_RESPONSE: u16 = 0x0010;
const DISASSOC: u16 = 0x00a0;
const DEAUTH: u16 = 0x00c0;
const MAX_OPEN_BODY: usize = 2304;

pub(super) fn decode_open_mpdu(payload: &[u8]) -> Result<Option<OpenMpdu<'_>>, Error> {
    let (desc, bytes) = payload.split_at_checked(DESCRIPTOR_BYTES).ok_or(Error::DescriptorLength)?;
    let length = usize::from(u16::from_le_bytes([desc[0], desc[1]]));
    let mpdu = bytes.get(..length).ok_or(Error::MpduLength)?;
    let status = u32::from_le_bytes(desc[12..16].try_into().unwrap());
    // Hardware-decrypted or security-tagged frames are not raw CCMP MPDUs.
    if desc[12] & STATUS_OK != STATUS_OK || status & STATUS_SECURITY != 0 || desc[3] & AMSDU != 0 {
        return Ok(None);
    }
    let ctrl = mpdu.get(..2).ok_or(Error::MpduLength)?;
    let control = u16::from_le_bytes([ctrl[0], ctrl[1]]);
    if control & (3 | MORE_FRAG | PROTECTED | ORDER) != 0 { return Ok(None); }
    let header_len = match control & FRAME_CONTROL_KIND {
        BEACON | PROBE_RESPONSE | AUTH | ASSOC_RESPONSE | DISASSOC | DEAUTH
            if control & DIRECTION == 0 => HEADER_BYTES,
        DATA if control & DIRECTION == FROM_DS => HEADER_BYTES,
        QOS_DATA if control & DIRECTION == FROM_DS => HEADER_BYTES + 2,
        _ => return Ok(None),
    };
    // This descriptor field is MIC+CRC, not universally FCS. In this
    // unprotected-only lane, accept only no footer or exactly one FCS.
    let footer = usize::from((desc[2] & MIC_CRC_LEN_MASK) >> 3);
    if !matches!(footer, 0 | 4) { return Ok(None); }
    let frame_len = length.checked_sub(footer).ok_or(Error::MpduLength)?;
    let padding = 2 * usize::from(desc[3] & PAD != 0);
    let body_start = header_len + padding;
    if frame_len < body_start || frame_len - body_start > MAX_OPEN_BODY { return Err(Error::MpduLength); }
    let reported_header = usize::from(desc[3] & HEADER_LENGTH_MASK) * 2;
    if reported_header != 0 && reported_header != header_len { return Err(Error::MpduLength); }
    let header = &mpdu[..header_len];
    if header[22] & 0x0f != 0 || !unicast(header[10..16].try_into().unwrap())
        || !unicast(header[16..22].try_into().unwrap()) || desc[34] == 0
        || (header_len == HEADER_BYTES + 2 && header[24] & 0x80 != 0)
    { return Ok(None); }
    let signal_dbm = [desc[32], desc[33]].into_iter().filter(|&energy| energy != 0)
        .min().map(|energy| -i16::from(energy));
    Ok(Some(OpenMpdu { header, body: &mpdu[body_start..frame_len], channel: desc[34], signal_dbm }))
}

/// Extract the BSSID only from a valid unprotected beacon/probe response.
pub(super) fn decode_sighting(payload: &[u8]) -> Result<Option<Sighting>, Error> {
    let Some(frame) = decode_open_mpdu(payload)? else { return Ok(None); };
    let control = u16::from_le_bytes([frame.header[0], frame.header[1]]);
    if !matches!(control & FRAME_CONTROL_KIND, BEACON | PROBE_RESPONSE) { return Ok(None); }
    if frame.body.len() < FIXED_PARAMETERS_BYTES { return Err(Error::MpduLength); }
    Ok(Some(Sighting {
        bssid: frame.header[16..22].try_into().unwrap(), channel: frame.channel, signal_dbm: frame.signal_dbm,
    }))
}

fn unicast(address: [u8; 6]) -> bool {
    address[0] & 1 == 0 && address != [0; 6]
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADDRESS: [u8; 6] = [0x02, 0xab, 0xcd, 0xef, 0x10, 0x20];

    fn beacon() -> [u8; 90] {
        let mut payload = [0; 90];
        payload[..2].copy_from_slice(&42u16.to_le_bytes());
        payload[2] = 0x20; // Four bytes of FCS included in mpdu_len.
        payload[3] = 0x20; // Two bytes of padding follow the MAC header.
        payload[12..16].copy_from_slice(&3u32.to_le_bytes());
        payload[32..35].copy_from_slice(&[200, 56, 11]);
        payload[48] = 0x80;
        payload[58..64].copy_from_slice(&ADDRESS);
        payload[64..70].copy_from_slice(&ADDRESS);
        payload
    }

    #[test]
    fn decodes_beacon_with_padding_and_fcs_and_selects_the_stronger_chain() {
        assert_eq!(MPDU_NOTIFICATION, (0, 0xc1));
        assert_eq!(
            decode_sighting(&beacon()),
            Ok(Some(Sighting {
                bssid: ADDRESS,
                channel: 11,
                signal_dbm: Some(-56),
            }))
        );
    }

    #[test]
    fn decodes_probe_response_when_firmware_has_removed_fcs_and_padding() {
        let mut payload = beacon();
        payload[..4].copy_from_slice(&[36, 0, 0, 0]);
        payload[48] = 0x50;
        payload[32..34].fill(0);
        assert_eq!(
            decode_sighting(&payload[..84]).unwrap().unwrap().signal_dbm,
            None
        );
        payload[33] = 255;
        assert_eq!(
            decode_sighting(&payload[..84]).unwrap().unwrap().signal_dbm,
            Some(-255)
        );
    }

    #[test]
    fn drops_frames_with_failed_crc_or_fifo_overrun() {
        for status in [0, 1, 2] {
            let mut payload = beacon();
            payload[12] = status;
            assert_eq!(decode_sighting(&payload), Ok(None));
        }
    }

    #[test]
    fn rejects_truncated_descriptor_mpdu_and_included_footer_or_padding() {
        let mut payload = beacon();
        assert_eq!(
            decode_sighting(&payload[..47]),
            Err(Error::DescriptorLength)
        );
        assert_eq!(decode_sighting(&payload[..89]), Err(Error::MpduLength));

        payload[0] = 41;
        assert_eq!(decode_sighting(&payload), Err(Error::MpduLength));
        payload[0] = 2;
        assert_eq!(decode_sighting(&payload), Err(Error::MpduLength));
    }

    #[test]
    fn drops_other_frame_types_and_invalid_management_addresses() {
        let mut payload = beacon();
        for control in [0x08u16, 0x40, 0x81, 0x0180, 0x0480, 0x4080, 0x8080] {
            payload[48..50].copy_from_slice(&control.to_le_bytes());
            assert_eq!(decode_sighting(&payload), Ok(None));
        }
        for bssid in [[0; 6], [0xff; 6], [1, 0, 0, 0, 0, 0]] {
            let mut payload = beacon();
            payload[64..70].copy_from_slice(&bssid);
            assert_eq!(decode_sighting(&payload), Ok(None));
        }
        let mut payload = beacon();
        payload[70] = 1; // Nonzero fragment number.
        assert_eq!(decode_sighting(&payload), Ok(None));
    }
    fn mpdu(control: u16, header_len: usize, padding: usize, footer: usize, body: &[u8]) -> ([u8;128], usize) {
        let mut p = [0u8;128];
        let len = header_len + padding + body.len() + footer;
        p[..2].copy_from_slice(&(len as u16).to_le_bytes());
        p[2] = (footer as u8) << 3;
        p[3] = (header_len / 2) as u8 | if padding != 0 { PAD } else { 0 };
        p[12..16].copy_from_slice(&3u32.to_le_bytes());
        p[32..35].copy_from_slice(&[80, 52, 6]);
        let f = DESCRIPTOR_BYTES;
        p[f..f+2].copy_from_slice(&control.to_le_bytes());
        p[f+4..f+10].copy_from_slice(&ADDRESS);
        p[f+10..f+16].copy_from_slice(&ADDRESS);
        p[f+16..f+22].copy_from_slice(&ADDRESS);
        p[f+header_len..f+header_len+padding].fill(0xcc);
        let start = f + header_len + padding;
        p[start..start+body.len()].copy_from_slice(body);
        p[start+body.len()..f+len].fill(0xdd);
        (p, f+len)
    }

    #[test]
    fn normalizes_auth_and_legacy_or_qos_data_without_pad_or_fcs() {
        let body = [0xaa,0xaa,0x03,0,0,0,0x88,0x8e,1,2,3];
        for (control, header, pad, footer) in [(AUTH,24,2,4), (DATA|FROM_DS,24,0,4), (QOS_DATA|FROM_DS,26,2,0)] {
            let (p,n) = mpdu(control,header,pad,footer,&body);
            let frame = decode_open_mpdu(&p[..n]).unwrap().unwrap();
            assert_eq!(frame.header, &p[DESCRIPTOR_BYTES..DESCRIPTOR_BYTES+header]);
            assert_eq!(frame.body, &body);
            assert_eq!((frame.channel,frame.signal_dbm),(6,Some(-52)));
            assert!(decode_sighting(&p[..n]).unwrap().is_none());
        }
    }

    #[test]
    fn never_presents_protected_or_hw_transformed_mpdu_as_unprotected() {
        let (p,n) = mpdu(QOS_DATA|FROM_DS,26,2,4,&[1,2,3]);
        let mut bad = p; bad[DESCRIPTOR_BYTES+1] |= 0x40;
        assert!(decode_open_mpdu(&bad[..n]).unwrap().is_none());
        for status in [3 | (1 << 11), 3 | (2 << 8), 3 | (7 << 8), 1, 2] {
            let mut bad=p; bad[12..16].copy_from_slice(&(status as u32).to_le_bytes());
            assert!(decode_open_mpdu(&bad[..n]).unwrap().is_none());
        }
        let mut bad=p; bad[3] |= AMSDU;
        assert!(decode_open_mpdu(&bad[..n]).unwrap().is_none());
        let mut bad=p; bad[DESCRIPTOR_BYTES+24] |= 0x80;
        assert!(decode_open_mpdu(&bad[..n]).unwrap().is_none());
        let mut bad=p; bad[2] = 0x40;
        assert!(decode_open_mpdu(&bad[..n]).unwrap().is_none());
    }

    #[test]
    fn rejects_invalid_lengths_direction_and_fragment_before_transport() {
        let (p,n)=mpdu(QOS_DATA|FROM_DS,26,2,4,&[1,2,3]);
        assert!(matches!(decode_open_mpdu(&p[..47]),Err(Error::DescriptorLength)));
        assert!(matches!(decode_open_mpdu(&p[..n-1]),Err(Error::MpduLength)));
        let mut bad=p; bad[3]=(bad[3]&!HEADER_LENGTH_MASK)|12;
        assert!(matches!(decode_open_mpdu(&bad[..n]),Err(Error::MpduLength)));
        for control in [QOS_DATA, QOS_DATA|(1<<8), QOS_DATA|DIRECTION, QOS_DATA|FROM_DS|MORE_FRAG, QOS_DATA|FROM_DS|ORDER] {
            let mut bad=p; bad[DESCRIPTOR_BYTES..DESCRIPTOR_BYTES+2].copy_from_slice(&control.to_le_bytes());
            assert!(decode_open_mpdu(&bad[..n]).unwrap().is_none());
        }
        let mut bad=p; bad[DESCRIPTOR_BYTES+22]|=1;
        assert!(decode_open_mpdu(&bad[..n]).unwrap().is_none());
    }

}
