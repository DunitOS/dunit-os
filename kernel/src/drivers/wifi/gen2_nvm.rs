//! Intel 22000 unified firmware NVM commands and response layouts.
//!
//! Wire definitions follow Linux iwlwifi fw/api/{commands,nvm-reg}.h and
//! OpenBSD iwx's iwx_run_init_mvm_ucode and iwx_nvm_get sequences.

const SYSTEM_GROUP: u8 = 0x02;
const REGULATORY_AND_NVM_GROUP: u8 = 0x0c;
const INIT_NVM: u32 = 1 << 1;
pub(super) const INIT_COMPLETE_GROUP: u8 = 0;
pub(super) const INIT_COMPLETE_OPCODE: u8 = 4;

#[derive(Clone, Copy, Debug)]
pub(super) struct Command {
    pub(super) group: u8,
    pub(super) opcode: u8,
    pub(super) payload: [u8; 4],
}

pub(super) const INIT_CONFIG: Command = Command {
    group: SYSTEM_GROUP,
    opcode: 0x03,
    payload: INIT_NVM.to_le_bytes(),
};
pub(super) const NVM_COMPLETE: Command = Command {
    group: REGULATORY_AND_NVM_GROUP,
    opcode: 0x00,
    payload: [0; 4],
};
pub(super) const GET_INFO: Command = Command {
    group: REGULATORY_AND_NVM_GROUP,
    opcode: 0x02,
    payload: [0; 4],
};

pub(super) const CHANNELS_22000: [u8; 51] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 36, 40, 44, 48, 52, 56, 60, 64, 68, 72, 76, 80,
    84, 88, 92, 96, 100, 104, 108, 112, 116, 120, 124, 128, 132, 136, 140, 144, 149, 153, 157, 161,
    165, 169, 173, 177, 181,
];
const V4_CHANNELS: usize = 110;
const REGULATORY_OFFSET: usize = 20;
const V3_CHANNEL_OFFSET: usize = 24;
const V4_CHANNEL_COUNT_OFFSET: usize = 24;
const V4_CHANNEL_OFFSET: usize = 28;
const V3_BYTES: usize = V3_CHANNEL_OFFSET + CHANNELS_22000.len() * 2 + 2;
pub(super) const MAX_INFO_BYTES: usize = V4_CHANNEL_OFFSET + V4_CHANNELS * 4;
const NVM_EMPTY_OTP: u32 = 1;
const SKU_BAND_24: u32 = 1;
const SKU_BAND_5: u32 = 1 << 1;
const CHANNEL_VALID: u32 = 1;
const CSR_MAC_ADDR_OTP: usize = 0x380;
const CSR_MAC_ADDR_STRAP: usize = 0x388;
const RESERVED_MAC: [u8; 6] = [0x02, 0xcc, 0xaa, 0xff, 0xee, 0x00];

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Error {
    Length(usize),
    ChannelCount(u32),
    MacAddress,
}

pub(super) struct Info {
    pub(super) empty_otp: bool,
    pub(super) nvm_version: u16,
    pub(super) board_type: u8,
    pub(super) n_hw_addrs: u8,
    pub(super) mac_flags: u32,
    pub(super) tx_chains: u32,
    pub(super) rx_chains: u32,
    pub(super) lar_enabled: bool,
    channel_flags: [u32; CHANNELS_22000.len()],
}

impl Info {
    /// Factory channel profiles used to seed runtime regulatory processing.
    /// Runtime permission to use a channel comes from the applicable domain.
    pub(super) fn nvm_channels(&self) -> impl Iterator<Item = (u8, u32)> + '_ {
        self.nvm_channel_slots().map(|(_,channel,flags)|(channel,flags))
    }

    /// Keep each wire slot even when preceding NVM channels are invalid.
    /// The firmware MCC response uses the same fixed channel table.
    pub(super) fn nvm_channel_slots(&self) -> impl Iterator<Item = (usize,u8,u32)> + '_ {
        CHANNELS_22000
            .into_iter()
            .zip(self.channel_flags.iter().copied())
            .enumerate()
            .filter_map(|(slot,(channel,flags))| {
                let band = if channel <= 14 { SKU_BAND_24 } else { SKU_BAND_5 };
                (self.mac_flags & band != 0 && flags & CHANNEL_VALID != 0)
                    .then_some((slot,channel,flags))
            })
    }

}

pub(super) fn parse_info(data: &[u8], nvm_v4: bool, lar_supported: bool) -> Result<Info, Error> {
    let expected = if nvm_v4 { MAX_INFO_BYTES } else { V3_BYTES };
    if data.len() != expected {
        return Err(Error::Length(data.len()));
    }

    let mut channel_flags = [0; CHANNELS_22000.len()];
    if nvm_v4 {
        let count = le32(&data[V4_CHANNEL_COUNT_OFFSET..]);
        if count > V4_CHANNELS as u32 {
            return Err(Error::ChannelCount(count));
        }
        // The wire array has fixed channel positions. Count describes valid
        // channels, which may be sparse. The Gen2 map uses the first 51 slots.
        for (flags, entry) in channel_flags
            .iter_mut()
            .zip(data[V4_CHANNEL_OFFSET..].chunks_exact(4))
        {
            *flags = le32(entry);
        }
    } else {
        for (flags, entry) in channel_flags
            .iter_mut()
            .zip(data[V3_CHANNEL_OFFSET..].chunks_exact(2))
        {
            *flags = u32::from(le16(entry));
        }
    }

    Ok(Info {
        empty_otp: le32(data) & NVM_EMPTY_OTP != 0,
        nvm_version: le16(&data[4..]),
        board_type: data[6],
        n_hw_addrs: data[7],
        mac_flags: le32(&data[8..]),
        tx_chains: le32(&data[12..]),
        rx_chains: le32(&data[16..]),
        lar_enabled: lar_supported && le32(&data[REGULATORY_OFFSET..]) != 0,
        channel_flags,
    })
}

pub(super) fn read_mac(mut read: impl FnMut(usize) -> u32) -> Result<[u8; 6], Error> {
    for pair in [CSR_MAC_ADDR_STRAP, CSR_MAC_ADDR_OTP] {
        let top = read(pair).to_be_bytes();
        let low = read(pair + 4);
        let bottom = (low as u16).to_be_bytes();
        let address = [top[0], top[1], top[2], top[3], bottom[0], bottom[1]];
        if low != u32::MAX && address[0] & 1 == 0 && address != [0; 6] && address != RESERVED_MAC {
            return Ok(address);
        }
    }
    Err(Error::MacAddress)
}

fn le16(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}

fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}
