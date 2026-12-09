//! Reflected IEEE CRC-32 for DunitFS v2 metadata.

const POLYNOMIAL: u32 = 0xedb8_8320;

static BYTE_TABLE: [u32; 256] = {
    let mut table = [0; 256];
    let mut index = 0;
    while index < table.len() {
        let mut remainder = index as u32;
        let mut bit = 0;
        while bit < u8::BITS {
            remainder = (remainder >> 1) ^ (POLYNOMIAL & 0u32.wrapping_sub(remainder & 1));
            bit += 1;
        }
        table[index] = remainder;
        index += 1;
    }
    table
};

pub(super) fn crc32(data: &[u8]) -> u32 {
    let mut remainder = u32::MAX;
    for &byte in data {
        let index = usize::from(remainder as u8 ^ byte);
        remainder = (remainder >> u8::BITS) ^ BYTE_TABLE[index];
    }
    !remainder
}

#[cfg(test)]
mod tests {
    use super::crc32;

    #[test]
    fn matches_ieee_check_values() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        let every_byte: [u8; 256] = core::array::from_fn(|index| index as u8);
        assert_eq!(crc32(&every_byte), 0x2905_8c73);
    }

    #[test]
    fn matches_the_installer_dunitfs_v2_slot() {
        // An empty 512-sector partition has 68 metadata sectors in use.
        // tools/install_disk.py hashes this slot with zlib and puts that CRC
        // in the primary and backup superblocks.
        let mut slot = [0; 33 * 512];
        slot[..8].fill(0xff);
        slot[8] = 0x0f;
        assert_eq!(crc32(&slot), 0x478e_5afb);
        slot[8] ^= 1;
        assert_ne!(crc32(&slot), 0x478e_5afb);
    }
}
