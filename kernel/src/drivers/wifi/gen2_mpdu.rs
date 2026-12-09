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
const UNSUPPORTED_CONTROL: u16 = (1 << 8) | (1 << 9) | (1 << 10) | (1 << 14) | (1 << 15);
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

/// Extract the BSSID from an unprotected, unfragmented beacon or probe response.
/// The caller filters channels against the scan request and drops malformed input.
pub(super) fn decode_sighting(payload: &[u8]) -> Result<Option<Sighting>, Error> {
    let (desc, bytes) = payload
        .split_at_checked(DESCRIPTOR_BYTES)
        .ok_or(Error::DescriptorLength)?;
    let length = usize::from(u16::from_le_bytes([desc[0], desc[1]]));
    let mpdu = bytes.get(..length).ok_or(Error::MpduLength)?;
    // The CRC and FIFO validity bits are in the low byte of the LE32 status.
    if desc[12] & STATUS_OK != STATUS_OK {
        return Ok(None);
    }

    // The high nibble of mac_flags1 encodes the footer in two-byte units.
    let footer = usize::from((desc[2] & MIC_CRC_LEN_MASK) >> 3);
    let frame_len = length.checked_sub(footer).ok_or(Error::MpduLength)?;
    let frame = &mpdu[..frame_len];
    let control = frame.get(..2).ok_or(Error::MpduLength)?;
    let control = u16::from_le_bytes([control[0], control[1]]);
    if !matches!(control & FRAME_CONTROL_KIND, BEACON | PROBE_RESPONSE)
        || control & UNSUPPORTED_CONTROL != 0
        || desc[3] & AMSDU != 0
    {
        return Ok(None);
    }

    // Firmware inserts padding after the header of these unprotected frames.
    let padding = 2 * usize::from(desc[3] & PAD != 0);
    if frame.len() < HEADER_BYTES + padding + FIXED_PARAMETERS_BYTES {
        return Err(Error::MpduLength);
    }
    let transmitter = frame[10..16].try_into().unwrap();
    let bssid = frame[16..22].try_into().unwrap();
    let channel = desc[34];
    if frame[22] & 0x0f != 0 || !unicast(transmitter) || !unicast(bssid) || channel == 0 {
        return Ok(None);
    }

    let signal_dbm = [desc[32], desc[33]]
        .into_iter()
        .filter(|&energy| energy != 0)
        .min()
        .map(|energy| -i16::from(energy));
    Ok(Some(Sighting {
        bssid,
        channel,
        signal_dbm,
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
}
