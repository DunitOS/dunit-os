//! Long TFH transmit frame descriptors for Intel Gen2.
//!
//! The descriptor layout and 4 GiB erratum follow Linux iwlwifi iwl-fh.h
//! and pcie/{internal.h,tx-gen2.c}. DMA buffer ownership stays with the
//! caller. TFH can write back into TB0, so it needs writable DMA memory.

pub(crate) const DESCRIPTOR_BYTES: usize = 256;
pub(crate) const FIRST_TB_BYTES: usize = 20;

const TRANSFER_COUNT_BYTES: usize = 2;
const TRANSFER_BYTES: usize = 10;
const MAX_TRANSFERS: usize = 25;
const MAX_TRANSFER_BYTES: usize = 4096 - 4;

#[derive(Clone, Copy)]
pub(crate) struct Transfer {
    pub(crate) address: u64,
    pub(crate) length: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Count,
    Length,
    Address,
}

pub(crate) fn encode(transfers: &[Transfer]) -> Result<[u8; DESCRIPTOR_BYTES], Error> {
    if !(1..=MAX_TRANSFERS).contains(&transfers.len()) {
        return Err(Error::Count);
    }

    let mut descriptor = [0; DESCRIPTOR_BYTES];
    descriptor[..TRANSFER_COUNT_BYTES].copy_from_slice(&(transfers.len() as u16).to_le_bytes());
    for (transfer, entry) in transfers
        .iter()
        .zip(descriptor[TRANSFER_COUNT_BYTES..].chunks_exact_mut(TRANSFER_BYTES))
    {
        if !(1..=MAX_TRANSFER_BYTES).contains(&transfer.length) {
            return Err(Error::Length);
        }
        let end = transfer
            .address
            .checked_add(transfer.length as u64)
            .ok_or(Error::Address)?;
        // An end exactly on a 4 GiB boundary also triggers the fetch bug.
        if transfer.address >> 32 != end >> 32 {
            return Err(Error::Address);
        }
        entry[..2].copy_from_slice(&(transfer.length as u16).to_le_bytes());
        entry[2..].copy_from_slice(&transfer.address.to_le_bytes());
    }
    Ok(descriptor)
}
