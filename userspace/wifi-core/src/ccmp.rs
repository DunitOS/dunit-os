//! CCMP-128 for unfragmented three-address infrastructure data frames.
use aes::Aes128;
use ccm::{
    aead::{AeadInPlace, KeyInit},
    consts::{U13, U8},
    Ccm,
};
use zeroize::Zeroize;

use crate::{frame::Header, Error};

type Cipher = Ccm<Aes128, U8, U13>;
const CCMP_HEADER_BYTES: usize = 8;
const TAG_BYTES: usize = 8;
const MAX_PN: u64 = (1 << 48) - 1;
pub(crate) const OVERHEAD: usize = CCMP_HEADER_BYTES + TAG_BYTES;

pub(crate) struct Key {
    cipher: Cipher,
    id: u8,
    tx_pn: u64,
    rx_pn: [u64; 17],
}

impl Key {
    pub(crate) fn new(raw: &[u8; 16], id: u8, receive_pn: u64) -> Result<Self, Error> {
        if id > 3 || receive_pn > MAX_PN {
            return Err(Error::Invalid);
        }
        Ok(Self {
            cipher: Cipher::new(raw.into()),
            id,
            tx_pn: 0,
            rx_pn: [receive_pn; 17],
        })
    }

    pub(crate) fn encrypt(
        &mut self,
        mac_header: &[u8],
        header: Header,
        plaintext: &[u8],
        out: &mut [u8],
    ) -> Result<usize, Error> {
        let bytes = plaintext.len() + OVERHEAD;
        let out = out.get_mut(..bytes).ok_or(Error::BufferTooSmall)?;
        let pn = self
            .tx_pn
            .checked_add(1)
            .filter(|&pn| pn <= MAX_PN)
            .ok_or(Error::State)?;
        let pn_le = pn.to_le_bytes();
        out[..CCMP_HEADER_BYTES].copy_from_slice(&[
            pn_le[0],
            pn_le[1],
            0,
            0x20 | (self.id << 6),
            pn_le[2],
            pn_le[3],
            pn_le[4],
            pn_le[5],
        ]);
        let (body, tag_out) = out[CCMP_HEADER_BYTES..].split_at_mut(plaintext.len());
        body.copy_from_slice(plaintext);
        let nonce = nonce(header, pn);
        let (aad, aad_len) = aad(mac_header, header);
        let tag = self
            .cipher
            .encrypt_in_place_detached((&nonce).into(), &aad[..aad_len], body)
            .map_err(|_| Error::Invalid)?;
        tag_out.copy_from_slice(&tag);
        self.tx_pn = pn;
        Ok(bytes)
    }

    pub(crate) fn decrypt(
        &mut self,
        mac_header: &[u8],
        header: Header,
        encrypted: &[u8],
        out: &mut [u8],
    ) -> Result<usize, Error> {
        let ccmp = encrypted.get(..CCMP_HEADER_BYTES).ok_or(Error::Malformed)?;
        if ccmp[2] != 0 || ccmp[3] != 0x20 | (self.id << 6) {
            return Err(Error::Malformed);
        }
        let pn = u64::from_le_bytes([ccmp[0], ccmp[1], ccmp[4], ccmp[5], ccmp[6], ccmp[7], 0, 0]);
        let replay_index = header.qos_tid.map_or(16, usize::from);
        if pn <= self.rx_pn[replay_index] {
            return Err(Error::Replay);
        }
        let bytes = encrypted
            .len()
            .checked_sub(OVERHEAD)
            .ok_or(Error::Malformed)?;
        let body = out.get_mut(..bytes).ok_or(Error::BufferTooSmall)?;
        body.copy_from_slice(&encrypted[CCMP_HEADER_BYTES..CCMP_HEADER_BYTES + bytes]);
        let tag = encrypted[CCMP_HEADER_BYTES + bytes..].into();
        let nonce = nonce(header, pn);
        let (aad, aad_len) = aad(mac_header, header);
        if self
            .cipher
            .decrypt_in_place_detached((&nonce).into(), &aad[..aad_len], body, tag)
            .is_err()
        {
            body.zeroize();
            return Err(Error::Integrity);
        }
        self.rx_pn[replay_index] = pn;
        Ok(bytes)
    }
}

fn nonce(header: Header, pn: u64) -> [u8; 13] {
    let mut nonce = [0; 13];
    nonce[0] = header.qos_tid.unwrap_or(0);
    nonce[1..7].copy_from_slice(&header.transmitter);
    nonce[7..].copy_from_slice(&pn.to_be_bytes()[2..]);
    nonce
}

fn aad(mac_header: &[u8], header: Header) -> ([u8; 24], usize) {
    let mut aad = [0; 24];
    // Mask the subtype bits that can change, Retry, Power Management, More Data
    // and the sequence number. This profile rejects fragmentation and +HTC.
    aad[0] = mac_header[0] & 0x8f;
    aad[1] = mac_header[1] & 0xc7;
    aad[2..20].copy_from_slice(&mac_header[4..22]);
    if let Some(tid) = header.qos_tid {
        aad[22] = tid;
        (aad, 24)
    } else {
        (aad, 22)
    }
}
