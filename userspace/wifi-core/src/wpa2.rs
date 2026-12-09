//! WPA2-Personal station EAPOL-Key exchange using the RSN version-2 descriptor.

use aes_kw::KekAes128;
use hmac::{Hmac, Mac};
use sha1::Sha1;
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

use crate::{
    scan::{wpa2_personal, WPA2_RSN},
    unicast, Address, Error,
};

const EAPOL_KEY: u8 = 3;
const RSN_DESCRIPTOR: u8 = 2;
const KEY_HEADER: usize = 99;
const BODY_HEADER: usize = KEY_HEADER - 4;
const MAX_KEY_DATA: usize = 512;
const MIC_OFFSET: usize = 81;
const MIC_LEN: usize = 16;
const KEY_DATA_LENGTH_OFFSET: usize = MIC_OFFSET + MIC_LEN;
const DESCRIPTOR_VERSION: u16 = 2;
const PAIRWISE: u16 = 1 << 3;
const INSTALL: u16 = 1 << 6;
const ACK: u16 = 1 << 7;
const MIC: u16 = 1 << 8;
const SECURE: u16 = 1 << 9;
const ENCRYPTED: u16 = 1 << 12;
const M1: u16 = DESCRIPTOR_VERSION | PAIRWISE | ACK;
const M2: u16 = DESCRIPTOR_VERSION | PAIRWISE | MIC;
const M3: u16 = DESCRIPTOR_VERSION | PAIRWISE | INSTALL | ACK | MIC | SECURE | ENCRYPTED;
const M4: u16 = DESCRIPTOR_VERSION | PAIRWISE | MIC | SECURE;
const GROUP_M1: u16 = DESCRIPTOR_VERSION | ACK | MIC | SECURE | ENCRYPTED;
const GROUP_M2: u16 = DESCRIPTOR_VERSION | MIC | SECURE;
const TEMPORAL_KEY_LEN: usize = 16;
const GTK_SELECTOR: [u8; 4] = [0x00, 0x0f, 0xac, 1];

type HmacSha1 = Hmac<Sha1>;

/// Derive a 256-bit PSK from a passphrase and the raw, case-sensitive SSID.
pub(crate) fn derive_pmk(ssid: &[u8], passphrase: &[u8]) -> Result<[u8; 32], Error> {
    if !(1..=32).contains(&ssid.len()) {
        return Err(Error::Invalid);
    }
    let mut pmk = Zeroizing::new([0u8; 32]);
    if passphrase.len() == 64 {
        for (byte, digits) in pmk.iter_mut().zip(passphrase.chunks_exact(2)) {
            *byte = hex_digit(digits[0])? << 4 | hex_digit(digits[1])?;
        }
    } else {
        if !(8..=63).contains(&passphrase.len())
            || !passphrase.iter().all(|byte| (b' '..=b'~').contains(byte))
        {
            return Err(Error::Invalid);
        }
        pbkdf2::pbkdf2_hmac::<Sha1>(passphrase, ssid, 4096, &mut *pmk);
    }
    Ok(*pmk)
}

fn hex_digit(digit: u8) -> Result<u8, Error> {
    match digit {
        b'0'..=b'9' => Ok(digit - b'0'),
        b'a'..=b'f' => Ok(digit - b'a' + 10),
        b'A'..=b'F' => Ok(digit - b'A' + 10),
        _ => Err(Error::Invalid),
    }
}

pub(crate) struct Installation {
    pub(crate) pairwise: Option<[u8; TEMPORAL_KEY_LEN]>,
    pub(crate) group: [u8; TEMPORAL_KEY_LEN],
    pub(crate) group_id: u8,
    pub(crate) group_receive_pn: u64,
}

impl Drop for Installation {
    fn drop(&mut self) {
        self.pairwise.zeroize();
        self.group.zeroize();
    }
}

pub(crate) struct Reply {
    pub(crate) bytes: usize,
    pub(crate) completes_pairwise: bool,
    pub(crate) install: Option<Installation>,
}

struct KeyFrame<'a> {
    raw: &'a [u8],
    version: u8,
    flags: u16,
    key_len: u16,
    replay: u64,
    nonce: &'a [u8; 32],
    key_data: &'a [u8],
}

impl<'a> KeyFrame<'a> {
    fn parse(raw: &'a [u8]) -> Result<Self, Error> {
        if raw.len() < KEY_HEADER
            || !(1..=3).contains(&raw[0])
            || raw[1] != EAPOL_KEY
            || usize::from(u16::from_be_bytes([raw[2], raw[3]])) != raw.len() - 4
        {
            return Err(Error::Malformed);
        }
        let flags = u16::from_be_bytes([raw[5], raw[6]]);
        if raw[4] != RSN_DESCRIPTOR || flags & 7 != DESCRIPTOR_VERSION {
            return Err(Error::Unsupported);
        }
        let key_data = &raw[KEY_HEADER..];
        let encoded_len =
            u16::from_be_bytes(raw[KEY_DATA_LENGTH_OFFSET..KEY_HEADER].try_into().unwrap());
        if usize::from(encoded_len) != key_data.len() || key_data.len() > MAX_KEY_DATA {
            return Err(Error::Malformed);
        }
        Ok(Self {
            raw,
            version: raw[0],
            flags,
            key_len: u16::from_be_bytes([raw[7], raw[8]]),
            replay: u64::from_be_bytes(raw[9..17].try_into().unwrap()),
            nonce: raw[17..49].try_into().unwrap(),
            key_data,
        })
    }

    fn authenticate(&self, kck: &[u8]) -> Result<(), Error> {
        let mut mac = HmacSha1::new_from_slice(kck).unwrap();
        mac.update(&self.raw[..MIC_OFFSET]);
        mac.update(&[0u8; MIC_LEN]);
        mac.update(&self.raw[KEY_DATA_LENGTH_OFFSET..]);
        mac.verify_truncated_left(&self.raw[MIC_OFFSET..KEY_DATA_LENGTH_OFFSET])
            .map_err(|_| Error::Integrity)
    }

    fn group_receive_pn(&self) -> Result<u64, Error> {
        let pn = u64::from_le_bytes(self.raw[65..73].try_into().unwrap());
        (pn < 1 << 48).then_some(pn).ok_or(Error::Malformed)
    }
}

struct Pairwise {
    anonce: [u8; 32],
    m1_replay: u64,
    ptk: Zeroizing<[u8; 48]>,
}

struct GroupKey {
    value: Zeroizing<[u8; TEMPORAL_KEY_LEN]>,
    id: u8,
    receive_pn: u64,
}

struct Active {
    replay: u64,
    group: GroupKey,
    // A replay counter may only repeat within the same message exchange.
    last_flags: u16,
}

pub(crate) struct Supplicant {
    pmk: Zeroizing<[u8; 32]>,
    station: Address,
    bssid: Address,
    snonce: Zeroizing<[u8; 32]>,
    pairwise: Option<Pairwise>,
    active: Option<Active>,
    expected_rsn: [u8; 255],
    expected_rsn_len: u8,
}

impl Supplicant {
    pub(crate) fn new(
        mut pmk: [u8; 32],
        station: Address,
        bssid: Address,
        mut snonce: [u8; 32],
    ) -> Result<Self, Error> {
        let stored_pmk = Zeroizing::new(pmk);
        let stored_snonce = Zeroizing::new(snonce);
        pmk.zeroize();
        snonce.zeroize();
        if !unicast(station) || !unicast(bssid) || station == bssid || *stored_snonce == [0; 32] {
            return Err(Error::Invalid);
        }
        Ok(Self {
            pmk: stored_pmk,
            station,
            bssid,
            snonce: stored_snonce,
            pairwise: None,
            active: None,
            expected_rsn: [0; 255],
            expected_rsn_len: 0,
        })
    }

    /// Bind the authenticator's M3 RSNE to the previously observed AP RSNE.
    pub(crate) fn expect_ap_rsn(&mut self, rsn: &[u8]) -> Result<(), Error> {
        if self.pairwise.is_some() {
            return Err(Error::State);
        }
        if rsn.len() > self.expected_rsn.len() || !wpa2_personal(rsn)? {
            return Err(Error::Unsupported);
        }
        self.expected_rsn[..rsn.len()].copy_from_slice(rsn);
        self.expected_rsn_len = rsn.len() as u8;
        Ok(())
    }

    pub(crate) fn receive(&mut self, eapol: &[u8], out: &mut [u8]) -> Result<Reply, Error> {
        let frame = KeyFrame::parse(eapol)?;
        match frame.flags {
            M1 => self.message_one(&frame, out),
            M3 => self.encrypted_reply(&frame, out, true),
            GROUP_M1 => self.encrypted_reply(&frame, out, false),
            _ => Err(Error::Unsupported),
        }
    }

    fn message_one(&mut self, frame: &KeyFrame<'_>, out: &mut [u8]) -> Result<Reply, Error> {
        if self.active.is_some() {
            // Pairwise rekey requires a new, caller-supplied SNonce.
            return Err(Error::State);
        }
        if usize::from(frame.key_len) != TEMPORAL_KEY_LEN
            || *frame.nonce == [0; 32]
            || *frame.nonce == *self.snonce
        {
            return Err(Error::Malformed);
        }
        if let Some(previous) = &self.pairwise {
            if frame.replay < previous.m1_replay || previous.anonce != *frame.nonce {
                return Err(Error::Replay);
            }
        }
        let ptk = derive_ptk(
            &self.pmk,
            self.station,
            self.bssid,
            &self.snonce,
            frame.nonce,
        );
        let bytes = write_reply(frame, M2, &self.snonce, &WPA2_RSN, &ptk[..16], out)?;
        self.pairwise = Some(Pairwise {
            anonce: *frame.nonce,
            m1_replay: frame.replay,
            ptk,
        });
        Ok(Reply {
            bytes,
            completes_pairwise: false,
            install: None,
        })
    }

    fn encrypted_reply(
        &mut self,
        frame: &KeyFrame<'_>,
        out: &mut [u8],
        pairwise_message: bool,
    ) -> Result<Reply, Error> {
        let pairwise = self.pairwise.as_ref().ok_or(Error::State)?;
        if pairwise_message {
            if *frame.nonce != pairwise.anonce || usize::from(frame.key_len) != TEMPORAL_KEY_LEN {
                return Err(Error::Malformed);
            }
            if frame.replay <= pairwise.m1_replay {
                return Err(Error::Replay);
            }
        } else {
            if self.active.is_none() {
                return Err(Error::State);
            }
            if !matches!(frame.key_len, 0 | 16) {
                return Err(Error::Malformed);
            }
        }
        if let Some(active) = &self.active {
            if frame.replay < active.replay
                || (frame.replay == active.replay && frame.flags != active.last_flags)
                || (pairwise_message && active.last_flags != M3)
            {
                return Err(Error::Replay);
            }
        }

        let kck = &pairwise.ptk[..16];
        frame.authenticate(kck)?;
        let expected_rsn = &self.expected_rsn[..usize::from(self.expected_rsn_len)];
        let gtk = unwrap_group_key(frame, &pairwise.ptk[16..32], pairwise_message, expected_rsn)?;
        let first = self.active.is_none();
        let install_group = if let Some(active) = &self.active {
            let same_value = bool::from(gtk.value[..].ct_eq(&active.group.value[..]));
            let same = same_value && gtk.id == active.group.id;
            if (same_value && !same)
                || (!same && (pairwise_message || frame.replay == active.replay))
            {
                return Err(Error::Replay);
            }
            !same
        } else {
            true
        };

        let flags = if pairwise_message { M4 } else { GROUP_M2 };
        let bytes = write_reply(frame, flags, &[0; 32], &[], kck, out)?;
        let install = install_group.then(|| Installation {
            pairwise: first.then(|| pairwise.ptk[32..48].try_into().unwrap()),
            group: *gtk.value,
            group_id: gtk.id,
            group_receive_pn: gtk.receive_pn,
        });
        if install_group {
            self.active = Some(Active {
                replay: frame.replay,
                group: gtk,
                last_flags: frame.flags,
            });
        } else if let Some(active) = &mut self.active {
            // Replayed M3 and Group M1 receive a reply without resetting the
            // driver's per-key receive or transmit packet numbers.
            active.replay = frame.replay;
            active.last_flags = frame.flags;
        }
        if first {
            self.pmk.zeroize();
            self.snonce.zeroize();
        }
        Ok(Reply {
            bytes,
            completes_pairwise: first,
            install,
        })
    }
}

fn derive_ptk(
    pmk: &[u8; 32],
    station: Address,
    ap: Address,
    snonce: &[u8; 32],
    anonce: &[u8; 32],
) -> Zeroizing<[u8; 48]> {
    let addresses = [station.min(ap), station.max(ap)];
    let nonces = [snonce.min(anonce), snonce.max(anonce)];
    let mut ptk = Zeroizing::new([0; 48]);
    for (counter, chunk) in ptk.chunks_mut(20).enumerate() {
        let mut mac = HmacSha1::new_from_slice(pmk).unwrap();
        mac.update(b"Pairwise key expansion\0");
        mac.update(&addresses[0]);
        mac.update(&addresses[1]);
        mac.update(nonces[0]);
        mac.update(nonces[1]);
        mac.update(&[counter as u8]);
        let mut digest = mac.finalize().into_bytes();
        chunk.copy_from_slice(&digest[..chunk.len()]);
        digest.as_mut_slice().zeroize();
    }
    ptk
}

fn write_reply(
    request: &KeyFrame<'_>,
    flags: u16,
    nonce: &[u8; 32],
    key_data: &[u8],
    kck: &[u8],
    out: &mut [u8],
) -> Result<usize, Error> {
    let length = KEY_HEADER + key_data.len();
    let reply = out.get_mut(..length).ok_or(Error::BufferTooSmall)?;
    reply.fill(0);
    reply[0] = request.version;
    reply[1] = EAPOL_KEY;
    reply[2..4].copy_from_slice(&((BODY_HEADER + key_data.len()) as u16).to_be_bytes());
    reply[4] = RSN_DESCRIPTOR;
    reply[5..7].copy_from_slice(&flags.to_be_bytes());
    reply[9..17].copy_from_slice(&request.replay.to_be_bytes());
    reply[17..49].copy_from_slice(nonce);
    reply[KEY_DATA_LENGTH_OFFSET..KEY_HEADER]
        .copy_from_slice(&(key_data.len() as u16).to_be_bytes());
    reply[KEY_HEADER..].copy_from_slice(key_data);
    let mut mac = HmacSha1::new_from_slice(kck).unwrap();
    mac.update(reply);
    reply[MIC_OFFSET..KEY_DATA_LENGTH_OFFSET]
        .copy_from_slice(&mac.finalize().into_bytes()[..MIC_LEN]);
    Ok(length)
}

fn unwrap_group_key(
    frame: &KeyFrame<'_>,
    kek: &[u8],
    require_rsn: bool,
    expected_rsn: &[u8],
) -> Result<GroupKey, Error> {
    let size = frame.key_data.len();
    if size < 24 || size % 8 != 0 {
        return Err(Error::Malformed);
    }
    let mut plain = Zeroizing::new([0u8; MAX_KEY_DATA]);
    let mut elements = &mut plain[..size - 8];
    KekAes128::try_from(kek)
        .unwrap()
        .unwrap(frame.key_data, elements)
        .map_err(|_| Error::Integrity)?;

    let mut gtk = None;
    let mut found_rsn = false;
    while !elements.is_empty() {
        // The AES key-data padding is a vendor element tag followed by zeros.
        if elements[0] == 221 && elements[1..].iter().all(|&byte| byte == 0) {
            break;
        }
        let head = elements.get(..2).ok_or(Error::Malformed)?;
        let (tag, length) = (head[0], usize::from(head[1]));
        let (value, rest) = elements[2..]
            .split_at_mut_checked(length)
            .ok_or(Error::Malformed)?;
        if tag == 48 {
            if found_rsn || !wpa2_personal(value)? {
                return Err(Error::Unsupported);
            }
            if !expected_rsn.is_empty() && value != expected_rsn {
                return Err(Error::Integrity);
            }
            found_rsn = true;
        } else if tag == 221 && value.starts_with(&GTK_SELECTOR) {
            if gtk.is_some() || value.len() != 22 || value[4] & !7 != 0 || value[5] != 0 {
                return Err(Error::Malformed);
            }
            gtk = Some(GroupKey {
                value: Zeroizing::new(value[6..].try_into().unwrap()),
                id: value[4] & 3,
                receive_pn: frame.group_receive_pn()?,
            });
        }
        elements = rest;
    }
    if require_rsn && !found_rsn {
        return Err(Error::Malformed);
    }
    gtk.ok_or(Error::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATION: Address = [2, 0, 0, 0, 0, 1];
    const AP: Address = [2, 0, 0, 0, 0, 2];
    const SNONCE: [u8; 32] = [0x11; 32];
    const ANONCE: [u8; 32] = [0x22; 32];
    const PMK: [u8; 32] = [
        0xf4, 0x2c, 0x6f, 0xc5, 0x2d, 0xf0, 0xeb, 0xef, 0x9e, 0xbb, 0x4b, 0x90, 0xb3, 0x8a, 0x5f,
        0x90, 0x2e, 0x83, 0xfe, 0x1b, 0x13, 0x5a, 0x70, 0xe2, 0x3a, 0xed, 0x76, 0x2e, 0x97, 0x10,
        0xa1, 0x2e,
    ];
    // Reference transcript from Python's hashlib.pbkdf2_hmac and hmac.digest.
    const PTK: [u8; 48] = [
        0xe9, 0xcd, 0xf3, 0xaf, 0xca, 0xce, 0xd6, 0x64, 0xd7, 0x0b, 0xc4, 0x3e, 0xcc, 0x94, 0xba,
        0x97, 0x0e, 0x89, 0x56, 0x8b, 0xd8, 0x5d, 0xe9, 0x9f, 0x26, 0x3a, 0xe7, 0x21, 0x34, 0xd9,
        0x94, 0x68, 0x5b, 0x88, 0x69, 0x4a, 0x82, 0x68, 0xc0, 0x5b, 0xfe, 0x4c, 0x53, 0xde, 0x87,
        0xb9, 0x7d, 0x81,
    ];
    const M2_MIC: [u8; 16] = [
        0x95, 0x31, 0x39, 0xe8, 0xbc, 0x3c, 0x07, 0x2a, 0x42, 0x65, 0x47, 0x39, 0xca, 0x39, 0x19,
        0xbe,
    ];
    const GROUP_A: [u8; 16] = [0x33; 16];
    const GROUP_B: [u8; 16] = [0x44; 16];

    fn packet<'a>(
        info: u16,
        replay: u64,
        nonce: &[u8; 32],
        rsc: u64,
        data: &[u8],
        out: &'a mut [u8],
    ) -> &'a mut [u8] {
        let end = 99 + data.len();
        let bytes = &mut out[..end];
        bytes.fill(0);
        bytes[0..2].copy_from_slice(&[2, 3]);
        bytes[2..4].copy_from_slice(&((end - 4) as u16).to_be_bytes());
        bytes[4] = 2;
        bytes[5..7].copy_from_slice(&info.to_be_bytes());
        bytes[7..9].copy_from_slice(&16u16.to_be_bytes());
        bytes[9..17].copy_from_slice(&replay.to_be_bytes());
        bytes[17..49].copy_from_slice(nonce);
        bytes[65..73].copy_from_slice(&rsc.to_le_bytes());
        bytes[97..99].copy_from_slice(&(data.len() as u16).to_be_bytes());
        bytes[99..].copy_from_slice(data);
        if info & MIC != 0 {
            let mut hmac = HmacSha1::new_from_slice(&PTK[..16]).unwrap();
            hmac.update(bytes);
            bytes[81..97].copy_from_slice(&hmac.finalize().into_bytes()[..16]);
        }
        bytes
    }

    fn encrypted_packet<'a>(
        info: u16,
        replay: u64,
        rsn: Option<&[u8]>,
        key: [u8; 16],
        key_id: u8,
        rsc: u64,
        storage: &'a mut [u8],
    ) -> &'a mut [u8] {
        let mut data = [0u8; 80];
        let offset = rsn.map_or(0, |element| {
            data[..element.len()].copy_from_slice(element);
            element.len()
        });
        data[offset..offset + 8].copy_from_slice(&[221, 22, 0, 0x0f, 0xac, 1, key_id, 0]);
        let end = offset + 24;
        data[offset + 8..end].copy_from_slice(&key);
        let padded = end.next_multiple_of(8);
        if padded != end {
            data[end] = 221;
        }
        let mut wrapped = [0u8; 88];
        let wrapped = &mut wrapped[..padded + 8];
        KekAes128::try_from(&PTK[16..32])
            .unwrap()
            .wrap(&data[..padded], wrapped)
            .unwrap();
        packet(info, replay, &ANONCE, rsc, wrapped, storage)
    }

    fn awaiting_m3() -> Supplicant {
        let mut session = Supplicant::new(PMK, STATION, AP, SNONCE).unwrap();
        session.expect_ap_rsn(&WPA2_RSN[2..]).unwrap();
        let mut input = [0u8; 99];
        let m1 = packet(M1, 1, &ANONCE, 0, &[], &mut input);
        let mut output = [0u8; 128];
        let reply = session.receive(m1, &mut output).unwrap();
        assert!(!reply.completes_pairwise && reply.install.is_none());
        assert_eq!(reply.bytes, 121);
        assert_eq!(&output[81..97], &M2_MIC);
        assert_eq!(&output[99..121], &WPA2_RSN);
        session
    }

    #[test]
    fn derives_known_passphrase_and_accepts_full_hex_psk() {
        assert_eq!(derive_pmk(b"IEEE", b"password"), Ok(PMK));
        assert_eq!(
            derive_pmk(
                b"IEEE",
                b"f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e"
            ),
            Ok(PMK)
        );
        assert_eq!(derive_pmk(b"IEEE", b"short"), Err(Error::Invalid));
        assert_eq!(derive_pmk(b"IEEE", &[b'X'; 64]), Err(Error::Invalid));
        assert_eq!(*derive_ptk(&PMK, STATION, AP, &SNONCE, &ANONCE), PTK);
    }

    #[test]
    fn validates_mic_and_rsn_before_installing_and_confirms_retransmission() {
        let mut session = awaiting_m3();
        let mut input = [0; 192];
        let mut output = [0; 128];
        let mut different_rsn = WPA2_RSN;
        different_rsn[20] = 0x80;
        let wrong_rsn = encrypted_packet(M3, 2, Some(&different_rsn), GROUP_A, 1, 7, &mut input);
        assert!(matches!(
            session.receive(wrong_rsn, &mut output),
            Err(Error::Integrity)
        ));

        let message = encrypted_packet(M3, 2, Some(&WPA2_RSN), GROUP_A, 1, 7, &mut input);
        message[MIC_OFFSET] ^= 1;
        assert!(matches!(
            session.receive(message, &mut output),
            Err(Error::Integrity)
        ));
        message[MIC_OFFSET] ^= 1;
        assert!(matches!(
            session.receive(message, &mut output[..98]),
            Err(Error::BufferTooSmall)
        ));
        let first = session.receive(message, &mut output).unwrap();
        assert!(first.completes_pairwise);
        let install = first.install.unwrap();
        assert_eq!(install.pairwise.as_ref().unwrap(), &PTK[32..48]);
        assert_eq!(install.group, GROUP_A);
        assert_eq!((install.group_id, install.group_receive_pn), (1, 7));
        let confirmation = KeyFrame::parse(&output[..first.bytes]).unwrap();
        assert_eq!(confirmation.flags, M4);
        assert_eq!(confirmation.replay, 2);
        assert_eq!(confirmation.nonce, &[0; 32]);
        confirmation.authenticate(&PTK[..16]).unwrap();

        let again = session.receive(message, &mut output).unwrap();
        assert_eq!(again.bytes, first.bytes);
        assert!(!again.completes_pairwise && again.install.is_none());
        let retry = encrypted_packet(M3, 3, Some(&WPA2_RSN), GROUP_A, 1, 8, &mut input);
        let later = session.receive(retry, &mut output).unwrap();
        assert!(!later.completes_pairwise && later.install.is_none());
        let replay = encrypted_packet(M3, 2, Some(&WPA2_RSN), GROUP_A, 1, 7, &mut input);
        assert!(matches!(
            session.receive(replay, &mut output),
            Err(Error::Replay)
        ));
    }

    #[test]
    fn installs_new_group_key_once_and_preserves_pairwise_key() {
        let mut session = awaiting_m3();
        let mut input = [0; 192];
        let mut output = [0; 128];
        let m3 = encrypted_packet(M3, 2, Some(&WPA2_RSN), GROUP_A, 1, 1, &mut input);
        assert!(session.receive(m3, &mut output).unwrap().completes_pairwise);

        let rekey = encrypted_packet(GROUP_M1, 3, None, GROUP_B, 2, 9, &mut input);
        let reply = session.receive(rekey, &mut output).unwrap();
        assert!(!reply.completes_pairwise);
        let install = reply.install.unwrap();
        assert!(install.pairwise.is_none());
        assert_eq!(install.group, GROUP_B);
        assert_eq!((install.group_id, install.group_receive_pn), (2, 9));
        let confirmation = KeyFrame::parse(&output[..reply.bytes]).unwrap();
        assert_eq!(confirmation.flags, GROUP_M2);
        confirmation.authenticate(&PTK[..16]).unwrap();
        assert!(session
            .receive(rekey, &mut output)
            .unwrap()
            .install
            .is_none());
        let changed_id = encrypted_packet(GROUP_M1, 4, None, GROUP_B, 1, 10, &mut input);
        assert!(matches!(
            session.receive(changed_id, &mut output),
            Err(Error::Replay)
        ));
    }
}
