use crate::{unicast, Address, Error, MAX_ETHERNET_BYTES};

pub(crate) const HEADER_BYTES: usize = 24;
pub(crate) const PROTECTED: u16 = 1 << 14;
pub(crate) const TO_DS: u16 = 1 << 8;
pub(crate) const FROM_DS: u16 = 1 << 9;
pub(crate) const RETRY: u16 = 1 << 11;
pub(crate) const DATA: u16 = 0x08;
pub(crate) const AUTH: u16 = 0xb0;
pub(crate) const ASSOC_REQUEST: u16 = 0x00;
pub(crate) const ASSOC_RESPONSE: u16 = 0x10;
pub(crate) const DISASSOC: u16 = 0xa0;
pub(crate) const DEAUTH: u16 = 0xc0;
pub(crate) const EAPOL: u16 = 0x888e;

const QOS_DATA: u16 = 0x88;
const SNAP: [u8; 6] = [0xaa, 0xaa, 0x03, 0, 0, 0];

#[derive(Clone, Copy)]
pub(crate) struct Header {
    pub(crate) control: u16,
    pub(crate) receiver: Address,
    pub(crate) transmitter: Address,
    pub(crate) third: Address,
    pub(crate) qos_tid: Option<u8>,
    pub(crate) sequence: u16,
    pub(crate) bytes: usize,
}

impl Header {
    pub(crate) fn parse(mpdu: &[u8]) -> Result<Self, Error> {
        let header = mpdu.get(..HEADER_BYTES).ok_or(Error::Malformed)?;
        let control = le16(header);
        // This station accepts unfragmented management and three-address data MPDUs.
        if control & (3 | (1 << 10) | (1 << 15)) != 0 || header[22] & 0x0f != 0 {
            return Err(Error::Unsupported);
        }
        let kind = control & 0x00fc;
        let direction = control & (TO_DS | FROM_DS);
        if kind & 0x0c == 0 && direction != 0
            || matches!(kind, DATA | QOS_DATA) && !matches!(direction, TO_DS | FROM_DS)
        {
            return Err(Error::Unsupported);
        }
        let qos_tid = match kind {
            QOS_DATA => {
                let qos = mpdu
                    .get(HEADER_BYTES..HEADER_BYTES + 2)
                    .ok_or(Error::Malformed)?;
                if qos[0] & 0x80 != 0 {
                    return Err(Error::Unsupported); // A-MSDU
                }
                Some(qos[0] & 0x0f)
            }
            DATA => None,
            _ if kind & 0x0c == 0 => None,
            _ => return Err(Error::Unsupported),
        };
        Ok(Self {
            control,
            receiver: header[4..10].try_into().unwrap(),
            transmitter: header[10..16].try_into().unwrap(),
            third: header[16..22].try_into().unwrap(),
            qos_tid,
            sequence: le16(&header[22..]) >> 4,
            bytes: HEADER_BYTES + usize::from(qos_tid.is_some()) * 2,
        })
    }

    pub(crate) fn kind(self) -> u16 {
        self.control & 0x00fc
    }

    pub(crate) fn protected(self) -> bool {
        self.control & PROTECTED != 0
    }

    pub(crate) fn data_from(self, bssid: Address, station: Address) -> bool {
        matches!(self.kind(), DATA | QOS_DATA)
            && self.control & (TO_DS | FROM_DS) == FROM_DS
            && self.transmitter == bssid
            && (self.receiver == station || self.receiver[0] & 1 != 0)
            && unicast(self.third)
    }
}

pub(crate) fn write_header(
    out: &mut [u8],
    control: u16,
    a1: Address,
    a2: Address,
    a3: Address,
    seq: u16,
) -> Result<(), Error> {
    let out = out.get_mut(..HEADER_BYTES).ok_or(Error::BufferTooSmall)?;
    out[..2].copy_from_slice(&control.to_le_bytes());
    out[2..4].fill(0);
    out[4..10].copy_from_slice(&a1);
    out[10..16].copy_from_slice(&a2);
    out[16..22].copy_from_slice(&a3);
    out[22..24].copy_from_slice(&((seq & 0x0fff) << 4).to_le_bytes());
    Ok(())
}

pub(crate) fn read_llc(body: &[u8]) -> Result<(u16, &[u8]), Error> {
    if body.len() < 8 || body[..6] != SNAP {
        return Err(Error::Malformed);
    }
    let protocol = u16::from_be_bytes([body[6], body[7]]);
    if protocol < 0x0600 {
        return Err(Error::Unsupported);
    }
    Ok((protocol, &body[8..]))
}

pub(crate) fn write_llc(out: &mut [u8], protocol: u16, payload: &[u8]) -> Result<usize, Error> {
    if protocol < 0x0600 || payload.len() > MAX_ETHERNET_BYTES - 14 {
        return Err(Error::Invalid);
    }
    let bytes = 8 + payload.len();
    let out = out.get_mut(..bytes).ok_or(Error::BufferTooSmall)?;
    out[..6].copy_from_slice(&SNAP);
    out[6..8].copy_from_slice(&protocol.to_be_bytes());
    out[8..].copy_from_slice(payload);
    Ok(bytes)
}

pub(crate) fn ethernet(
    out: &mut [u8],
    header: Header,
    protocol: u16,
    payload: &[u8],
) -> Result<usize, Error> {
    if payload.len() > MAX_ETHERNET_BYTES - 14 {
        return Err(Error::Invalid);
    }
    // netd's packet interface expects a 60-byte minimum frame without FCS.
    let bytes = (14 + payload.len()).max(60);
    let out = out.get_mut(..bytes).ok_or(Error::BufferTooSmall)?;
    out[..6].copy_from_slice(&header.receiver);
    out[6..12].copy_from_slice(&header.third);
    out[12..14].copy_from_slice(&protocol.to_be_bytes());
    out[14..14 + payload.len()].copy_from_slice(payload);
    out[14 + payload.len()..].fill(0);
    Ok(bytes)
}

pub(crate) fn le16(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}
