//! Pure canonical GPT preservation editor. No block writes or MBR changes.
use super::*;
use super::super::policy::{ESP_TYPE_GUID, DUNIT_SYSTEM_TYPE_GUID, DUNIT_DATA_TYPE_GUID};
const SECTOR: usize = 512;
pub(crate) const ENTRY_BYTES: usize = GPT_ENTRY_COUNT as usize * GPT_ENTRY_SIZE;
const ENTRY_BLOCKS: u64 = (ENTRY_BYTES / SECTOR) as u64;
pub(crate) struct RawGpt<'a> {
    pub(crate) mbr: &'a [u8; SECTOR],
    pub(crate) primary_header: &'a [u8; SECTOR],
    pub(crate) backup_header: &'a [u8; SECTOR],
    pub(crate) primary_entries: &'a [u8],
    pub(crate) backup_entries: &'a [u8],
}
impl RawGpt<'_> {
    pub(crate) fn unchanged(&self, other: &Self) -> bool {
        self.mbr == other.mbr && self.primary_header == other.primary_header
            && self.backup_header == other.backup_header
            && self.primary_entries == other.primary_entries
            && self.backup_entries == other.backup_entries
    }
}
#[derive(Clone, Copy)]
pub(crate) enum Target {
    Existing { index: u32, unique_guid: [u8; 16] },
    Free { first_lba: u64, last_lba: u64 },
}
fn inside(first: u64, last: u64, outer_first: u64, outer_last: u64) -> bool {
    first <= last && first >= outer_first && last <= outer_last
}
fn overlap(first: u64, last: u64, other_first: u64, other_last: u64) -> bool {
    first <= other_last && other_first <= last
}
fn decode_table(header: &Header, entries: &[u8]) -> Result<Table, GptError> {
    let mut table = Table { disk_guid: header.disk_guid,
        first_usable_lba: header.first_usable_lba, last_usable_lba: header.last_usable_lba,
        partitions: [None; MAX_PARTITIONS], partition_count: 0 };
    for (index, entry) in entries.chunks_exact(GPT_ENTRY_SIZE).enumerate() {
        append_partition(&mut table, header, index as u32 + 1, entry)?;
    }
    Ok(table)
}
fn canonical(device: BlockDeviceInfo, raw: &RawGpt<'_>) -> Result<(Header, Table), GptError> {
    if device.block_size != SECTOR { return Err(GptError::UnsupportedBlockSize); }
    validate_device(device)?;
    // Ordinary protective GPT only, not hybrid MBR or reduced BIOS entries.
    if raw.mbr[510..512] != [0x55, 0xaa] || raw.mbr[446 + 4] != 0xee
        || le_u32(raw.mbr, 446 + 8) != 1
        || le_u32(raw.mbr, 446 + 12) != (device.blocks - 1).min(u32::MAX as u64) as u32
        || raw.mbr[462..510].iter().any(|&byte| byte != 0)
    { return Err(GptError::InvalidHeader); }
    if raw.primary_entries.len() != ENTRY_BYTES || raw.backup_entries.len() != ENTRY_BYTES {
        return Err(GptError::InvalidHeader);
    }
    let a = parse_header(raw.primary_header, device, CopySide::Primary)?;
    let b = parse_header(raw.backup_header, device, CopySide::Backup)?;
    if le_u32(raw.primary_header, 12) != GPT_HEADER_SIZE as u32
        || le_u32(raw.backup_header, 12) != GPT_HEADER_SIZE as u32
        || a.entry_count != GPT_ENTRY_COUNT || b.entry_count != GPT_ENTRY_COUNT
        || a.entry_size != GPT_ENTRY_SIZE || b.entry_size != GPT_ENTRY_SIZE
        || a.entries_lba != 2 || b.entries_lba != device.blocks - 1 - ENTRY_BLOCKS
        || a.disk_guid != b.disk_guid || a.first_usable_lba != b.first_usable_lba
        || a.last_usable_lba != b.last_usable_lba
    { return Err(GptError::InvalidHeader); }
    let crc = crc32(raw.primary_entries);
    if crc != a.entries_crc32 || crc32(raw.backup_entries) != b.entries_crc32
        || raw.primary_entries != raw.backup_entries
    { return Err(GptError::InvalidTableCrc); }
    Ok((a, decode_table(&a, raw.primary_entries)?))
}
/// Read-only validated planner view. The raw bytes remain the authority.
pub(crate) fn table(device: BlockDeviceInfo, raw: &RawGpt<'_>) -> Result<Table, GptError> {
    canonical(device, raw).map(|(_, table)| table)
}
fn reseal(header: &mut [u8; SECTOR], entries_crc: u32) {
    header[88..92].copy_from_slice(&entries_crc.to_le_bytes());
    header[16..20].fill(0);
    let crc = crc32(&header[..GPT_HEADER_SIZE]);
    header[16..20].copy_from_slice(&crc.to_le_bytes());
}
/// Prepare candidate bytes only. On Err output is not eligible for commit.
pub(crate) fn prepare(
    device: BlockDeviceInfo, raw: &RawGpt<'_>, target: Target,
    placements: &[(u32, PartitionSpec<'_>)], entries: &mut [u8],
    primary: &mut [u8; SECTOR], backup: &mut [u8; SECTOR],
) -> Result<(), GptError> {
    let (_, table) = canonical(device, raw)?;
    if device.readonly { return Err(GptError::Block(BlockError::Io)); }
    if entries.len() != ENTRY_BYTES { return Err(GptError::InvalidHeader); }
    if table.partitions.iter().flatten().any(|p| p.type_guid == DUNIT_SYSTEM_TYPE_GUID
        || p.type_guid == DUNIT_DATA_TYPE_GUID)
    { return Err(GptError::InvalidPartition); }
    let (first, last, selected_index) = match target {
        Target::Existing { index, unique_guid } => {
            let old = table.partitions.iter().flatten()
                .find(|p| p.index == index && p.unique_guid == unique_guid)
                .ok_or(GptError::InvalidPartition)?;
            if old.type_guid == ESP_TYPE_GUID || old.attributes != 0 { return Err(GptError::InvalidPartition); }
            (old.first_lba, old.last_lba, Some(index))
        }
        Target::Free { first_lba, last_lba } => {
            if !inside(first_lba, last_lba, table.first_usable_lba, table.last_usable_lba)
                || table.partitions.iter().flatten().any(|p|
                    overlap(first_lba, last_lba, p.first_lba, p.last_lba))
            { return Err(GptError::InvalidPartition); }
            (first_lba, last_lba, None)
        }
    };
    let roles = [ESP_TYPE_GUID, DUNIT_SYSTEM_TYPE_GUID, DUNIT_DATA_TYPE_GUID];
    let labels = ["DUNIT-ESP", "DUNIT-SYSTEM", "DUNIT-DATA"];
    if !(2..=3).contains(&placements.len())
        || selected_index.is_some_and(|i| placements[1].0 != i)
        || placements.windows(2).any(|p| p[0].1.last_lba.checked_add(1) != Some(p[1].1.first_lba))
        || placements.iter().enumerate().any(|(i,p)| placements[..i].iter().any(|q| q.0 == p.0 || q.1.unique_guid == p.1.unique_guid))
    { return Err(GptError::InvalidPartition); }
    for (number, (index, spec)) in placements.iter().enumerate() {
        if *index == 0 || *index > GPT_ENTRY_COUNT || spec.type_guid != roles[number]
            || spec.name != labels[number] || spec.attributes != 0 || is_zero_guid(&spec.unique_guid)
            || spec.unique_guid == table.disk_guid
            || !inside(spec.first_lba, spec.last_lba, first, last)
            || table.partitions.iter().flatten().any(|p| p.unique_guid == spec.unique_guid)
        { return Err(GptError::InvalidPartition); }
        let offset = (*index as usize - 1) * GPT_ENTRY_SIZE;
        let old = &raw.primary_entries[offset..offset + GPT_ENTRY_SIZE];
        // Do not repurpose nominally empty entries with stale nonzero bytes.
        if Some(*index) != selected_index && old.iter().any(|&byte| byte != 0) {
            return Err(GptError::InvalidPartition);
        }
    }
    entries.copy_from_slice(raw.primary_entries);
    for (index, spec) in placements {
        let offset = (*index as usize - 1) * GPT_ENTRY_SIZE;
        let slot = &mut entries[offset..offset + GPT_ENTRY_SIZE];
        slot.fill(0);
        encode_partition(slot, spec);
    }
    primary.copy_from_slice(raw.primary_header);
    backup.copy_from_slice(raw.backup_header);
    let crc = crc32(entries);
    reseal(primary, crc);
    reseal(backup, crc);
    canonical(device, &RawGpt { mbr: raw.mbr, primary_header: primary, backup_header: backup,
        primary_entries: entries, backup_entries: entries })?;
    Ok(())
}
