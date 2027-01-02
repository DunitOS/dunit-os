//! Read-only candidates for Qualcomm PCI Wi-Fi 5/6/7. No radio, firmware
//! loading, board selection, PCI claim, MMIO or DMA operation is performed.
//! IDs, envelopes and resource contracts: Linux v6.15 ath{10,11,12}k
//! pci.c/h, hw.h, core.c and ath12k/fw.c/h. Candidate files: linux-firmware
//! 20250613 (12fe085fa4096dedd82a9af0901fb8721379011f), WHENCE.

const MAX_FILE: usize = 32 * 1024 * 1024;
const MAX_RECORDS: usize = 4096;
const MAX_BOARD_NAME: usize = 199; // upstream boardname buffer is 200 incl. NUL

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Format {
    Board10, Board11, Board12, Firmware10, Firmware12, Opaque,
}

#[derive(Clone, Copy)]
pub(super) struct FileSpec {
    pub(super) path: &'static str,
    pub(super) format: Format,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Family { Ath10k, Ath11k, Ath12k }

impl Family {
    pub(super) fn name(self) -> &'static str {
        match self { Self::Ath10k => "ath10k", Self::Ath11k => "ath11k", Self::Ath12k => "ath12k" }
    }
    pub(super) fn streaming_dma_bits(self) -> u8 {
        match self { Self::Ath11k => 36, Self::Ath10k | Self::Ath12k => 32 }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Candidate {
    pub(super) label: &'static str,
    pub(super) family: Family,
    pub(super) files: &'static [FileSpec],
}

macro_rules! file {
    ($path:literal, $kind:ident) => {
        FileSpec { path: concat!("/system/firmware/qualcomm/", $path), format: Format::$kind }
    };
}

const QCA6174: &[FileSpec] = &[
    file!("ath10k/QCA6174/hw2.1/board-2.bin", Board10),
    file!("ath10k/QCA6174/hw2.1/firmware-5.bin", Firmware10),
    file!("ath10k/QCA6174/hw3.0/board-2.bin", Board10),
    file!("ath10k/QCA6174/hw3.0/firmware-6.bin", Firmware10),
];
const QCA9377: &[FileSpec] = &[
    file!("ath10k/QCA9377/hw1.0/board-2.bin", Board10),
    file!("ath10k/QCA9377/hw1.0/firmware-5.bin", Firmware10),
    file!("ath10k/QCA9377/hw1.0/firmware-6.bin", Firmware10),
];
const QCA988X: &[FileSpec] = &[
    file!("ath10k/QCA988X/hw2.0/board.bin", Opaque),
    file!("ath10k/QCA988X/hw2.0/firmware-5.bin", Firmware10),
];
const QCA99X0: &[FileSpec] = &[
    file!("ath10k/QCA99X0/hw2.0/board-2.bin", Board10),
    file!("ath10k/QCA99X0/hw2.0/firmware-5.bin", Firmware10),
];
const QCA9887: &[FileSpec] = &[
    file!("ath10k/QCA9887/hw1.0/board.bin", Opaque),
    file!("ath10k/QCA9887/hw1.0/firmware-5.bin", Firmware10),
];
const QCA9888: &[FileSpec] = &[
    file!("ath10k/QCA9888/hw2.0/board-2.bin", Board10),
    file!("ath10k/QCA9888/hw2.0/firmware-5.bin", Firmware10),
];
const QCA9984: &[FileSpec] = &[
    file!("ath10k/QCA9984/hw1.0/board-2.bin", Board10),
    file!("ath10k/QCA9984/hw1.0/firmware-5.bin", Firmware10),
];
const QCA6390: &[FileSpec] = &[
    file!("ath11k/QCA6390/hw2.0/board-2.bin", Board11),
    file!("ath11k/QCA6390/hw2.0/amss.bin", Opaque),
    file!("ath11k/QCA6390/hw2.0/m3.bin", Opaque),
];
// WHENCE aliases hw2.1 of WCN6855 to these same hw2.0 bytes. The distinct
// QCA2066 and QCA6698AQ subversions share PCI identity, not firmware identity.
const WCN6855: &[FileSpec] = &[
    file!("ath11k/WCN6855/hw2.0/board-2.bin", Board11),
    file!("ath11k/WCN6855/hw2.0/amss.bin", Opaque),
    file!("ath11k/WCN6855/hw2.0/m3.bin", Opaque),
    file!("ath11k/WCN6855/hw2.0/regdb.bin", Opaque),
    file!("ath11k/QCA2066/hw2.1/board-2.bin", Board11),
    file!("ath11k/QCA2066/hw2.1/amss.bin", Opaque),
    file!("ath11k/QCA2066/hw2.1/m3.bin", Opaque),
    file!("ath11k/QCA6698AQ/hw2.1/board-2.bin", Board11),
    file!("ath11k/QCA6698AQ/hw2.1/amss.bin", Opaque),
    file!("ath11k/QCA6698AQ/hw2.1/m3.bin", Opaque),
];
const QCN9074: &[FileSpec] = &[
    file!("ath11k/QCN9074/hw1.0/board-2.bin", Board11),
    file!("ath11k/QCN9074/hw1.0/amss.bin", Opaque),
    file!("ath11k/QCN9074/hw1.0/m3.bin", Opaque),
];
const WCN7850: &[FileSpec] = &[
    file!("ath12k/WCN7850/hw2.0/board-2.bin", Board12),
    file!("ath12k/WCN7850/hw2.0/amss.bin", Opaque),
    file!("ath12k/WCN7850/hw2.0/m3.bin", Opaque),
];
const QCN9274: &[FileSpec] = &[
    file!("ath12k/QCN9274/hw2.0/board-2.bin", Board12),
    file!("ath12k/QCN9274/hw2.0/firmware-2.bin", Firmware12),
];

pub(super) fn lookup(vendor: u16, device: u16) -> Option<Candidate> {
    use Family::*;
    let (label, family, files) = match (vendor, device) {
        (0x168c, 0x003c) | (0x0777, 0x11ac) => ("Qualcomm Atheros QCA988X", Ath10k, QCA988X),
        (0x168c, 0x003e) => ("Qualcomm Atheros QCA6174", Ath10k, QCA6174),
        (0x168c, 0x0041) => ("Qualcomm Atheros QCA6164", Ath10k, QCA6174),
        (0x168c, 0x0042) => ("Qualcomm Atheros QCA9377 candidate", Ath10k, QCA9377),
        (0x168c, 0x0040) => ("Qualcomm Atheros QCA99X0", Ath10k, QCA99X0),
        (0x168c, 0x0050) => ("Qualcomm Atheros QCA9887", Ath10k, QCA9887),
        (0x168c, 0x0056) => ("Qualcomm Atheros QCA9888", Ath10k, QCA9888),
        (0x168c, 0x0046) => ("Qualcomm Atheros QCA9984", Ath10k, QCA9984),
        (0x17cb, 0x1101) => ("Qualcomm QCA6390", Ath11k, QCA6390),
        (0x17cb, 0x1103) => ("Qualcomm WCN6855", Ath11k, WCN6855),
        (0x17cb, 0x1104) => ("Qualcomm QCN9074", Ath11k, QCN9074),
        (0x17cb, 0x1107) => ("Qualcomm WCN7850", Ath12k, WCN7850),
        (0x17cb, 0x1109) => ("Qualcomm QCN9274", Ath12k, QCN9274),
        _ => return None,
    };
    Some(Candidate { label, family, files })
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Error { TooLarge, Empty, Header, Truncated, Records, Unknown, Name, Layout, Duplicate }

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Detail {
    Boards { objects: usize, names: usize, extra_objects: usize, extra_names: usize },
    Firmware { primary: usize, secondary: usize, extra: usize },
    Opaque,
}

fn bounded(bytes: &[u8]) -> Result<(), Error> {
    if bytes.is_empty() { return Err(Error::Empty); }
    if bytes.len() > MAX_FILE { return Err(Error::TooLarge); }
    Ok(())
}

fn body<'a>(bytes: &'a [u8], magic: &[u8]) -> Result<&'a [u8], Error> {
    bounded(bytes)?;
    if !bytes.starts_with(magic) { return Err(Error::Header); }
    bytes.get((magic.len() + 3) & !3..).ok_or(Error::Truncated)
}

fn next_ie<'a>(remaining: &mut &'a [u8], records: &mut usize) -> Result<Option<(u32, &'a [u8])>, Error> {
    if remaining.is_empty() { return Ok(None); }
    if *records >= MAX_RECORDS { return Err(Error::Records); }
    *records += 1;
    let hdr = remaining.get(..8).ok_or(Error::Truncated)?;
    let id = u32::from_le_bytes(hdr[..4].try_into().unwrap());
    let len = u32::from_le_bytes(hdr[4..].try_into().unwrap()) as usize;
    let end = 8usize.checked_add(len).ok_or(Error::Truncated)?;
    let padded = end.checked_add(3).ok_or(Error::Truncated)? & !3;
    let data = remaining.get(8..end).ok_or(Error::Truncated)?;
    *remaining = remaining.get(padded..).ok_or(Error::Truncated)?;
    Ok(Some((id, data)))
}

fn inspect_boards(bytes: &[u8], magic: &[u8]) -> Result<Detail, Error> {
    let mut outer = body(bytes, magic)?;
    let (mut boards, mut names, mut extras, mut extra_names, mut records) = (0, 0, 0, 0, 0);
    while let Some((kind, mut inner)) = next_ie(&mut outer, &mut records)? {
        if kind > 1 { return Err(Error::Unknown); }
        let mut group_names = 0;
        let mut seen_data = false;
        while let Some((id, data)) = next_ie(&mut inner, &mut records)? {
            match id {
                0 if !seen_data => {
                    if data.is_empty() || data.len() > MAX_BOARD_NAME || !data.iter().all(|b| (0x20..=0x7e).contains(b)) {
                        return Err(Error::Name);
                    }
                    group_names += 1;
                }
                1 if !seen_data && group_names > 0 && !data.is_empty() => seen_data = true,
                0 | 1 => return Err(Error::Layout),
                _ => return Err(Error::Unknown),
            }
        }
        if !seen_data { return Err(Error::Layout); }
        if kind == 0 { boards += 1; names += group_names; }
        else { extras += 1; extra_names += group_names; }
    }
    if boards == 0 { return Err(Error::Empty); }
    Ok(Detail::Boards { objects: boards, names, extra_objects: extras, extra_names })
}

fn inspect_firmware(bytes: &[u8], newer: bool) -> Result<Detail, Error> {
    let magic: &[u8] = if newer { b"QCOM-ATH12K-FW\0" } else { b"QCA-ATH10K\0" };
    let mut remaining = body(bytes, magic)?;
    let mut seen = 0u16;
    let mut records = 0;
    let mut sizes = [0; 8];
    while let Some((id, data)) = next_ie(&mut remaining, &mut records)? {
        if id > if newer { 4 } else { 7 } { return Err(Error::Unknown); }
        let bit = 1u16 << id;
        if seen & bit != 0 { return Err(Error::Duplicate); }
        seen |= bit;
        // Metadata width is part of the stated container layout. Padding is
        // deliberately opaque: official containers can use nonzero padding.
        if data.is_empty() || (if newer { id == 0 } else { matches!(id, 1 | 5 | 6) }) && data.len() != 4 {
            return Err(Error::Layout);
        }
        sizes[id as usize] = data.len();
    }
    let (primary, secondary, extra) = if newer { (sizes[2], sizes[3], sizes[4]) } else { (sizes[3], sizes[4], sizes[7]) };
    if primary == 0 || newer && secondary == 0 { return Err(Error::Layout); }
    Ok(Detail::Firmware { primary, secondary, extra })
}

pub(super) fn inspect(bytes: &[u8], format: Format) -> Result<Detail, Error> {
    match format {
        Format::Board10 => inspect_boards(bytes, b"QCA-ATH10K-BOARD\0"),
        Format::Board11 => inspect_boards(bytes, b"QCA-ATH11K-BOARD\0"),
        Format::Board12 => inspect_boards(bytes, b"QCA-ATH12K-BOARD\0"),
        Format::Firmware10 => inspect_firmware(bytes, false),
        Format::Firmware12 => inspect_firmware(bytes, true),
        // MHI image, legacy board and standalone regdb formats remain opaque.
        Format::Opaque => { bounded(bytes)?; Ok(Detail::Opaque) }
    }
}
