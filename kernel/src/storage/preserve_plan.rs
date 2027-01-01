//! Pure preservation-mode install planning. Sector ranges are half-open.
//! No I/O or authorization: the caller must first validate both GPT copies
//! and explicitly confirm an exact current plan before any mutation.
use super::policy::ESP_TYPE_GUID;

pub const ALIGN: u64 = 2048; // 1 MiB at 512-byte logical sectors
const ENTRIES: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidSnapshot, InvalidRange, InvalidSize, NotFound, StaleSelection,
    ProtectedPartition, NoSlot, GuidCollision, TooSmall, OutputTooSmall,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Range {
    pub start: u64,
    pub end: u64,
}
impl Range {
    pub fn checked(start: u64, end: u64) -> Result<Self, Error> {
        if start >= end { Err(Error::InvalidRange) } else { Ok(Self { start, end }) }
    }
    pub fn inclusive(first: u64, last: u64) -> Result<Self, Error> {
        Self::checked(first, last.checked_add(1).ok_or(Error::InvalidRange)?)
    }
    pub fn blocks(self) -> Option<u64> {
        self.end.checked_sub(self.start).filter(|n| *n > 0)
    }
    pub fn contains(self, other: Self) -> bool {
        other.start < other.end && self.start <= other.start && other.end <= self.end
    }
    pub fn overlaps(self, other: Self) -> bool {
        self.start < other.end && other.start < self.end
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Partition {
    pub index: u32,
    pub kind: [u8; 16],
    pub guid: [u8; 16],
    pub range: Range,
    pub attributes: u64,
}

pub struct Snapshot<'a> {
    pub disk_guid: [u8; 16],
    pub disk_blocks: u64,
    pub sector_bytes: u32,
    pub entry_count: u32,
    pub usable: Range,
    pub parts: &'a [Partition],
}
impl Snapshot<'_> {
    pub fn validate(&self) -> Result<(), Error> {
        let end = self.disk_blocks.checked_sub(33).ok_or(Error::InvalidSnapshot)?;
        if self.sector_bytes != 512 || self.entry_count != ENTRIES as u32
            || self.disk_guid == [0;16] || self.parts.len() > ENTRIES
            || self.usable.start < 34 || self.usable.end > end
            || self.usable.blocks().is_none()
        { return Err(Error::InvalidSnapshot); }
        for (i,p) in self.parts.iter().enumerate() {
            if p.index == 0 || p.index > self.entry_count || p.kind == [0;16]
                || p.guid == [0;16] || !self.usable.contains(p.range)
                || self.parts[..i].iter().any(|q|q.index == p.index || q.guid == p.guid || q.range.overlaps(p.range))
            { return Err(Error::InvalidSnapshot); }
        }
        Ok(())
    }
    fn part(&self, index: u32) -> Result<Partition, Error> {
        self.parts.iter().copied().find(|p| p.index == index).ok_or(Error::NotFound)
    }
}

fn align_up(value: u64) -> Option<u64> {
    let remainder = value % ALIGN;
    if remainder == 0 { Some(value) } else { value.checked_add(ALIGN - remainder) }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FreeCandidate {
    pub gap: Range,
    pub allocate: Range,
}
impl FreeCandidate {
    pub const EMPTY: Self = Self { gap: Range { start: 0, end: 0 }, allocate: Range { start: 0, end: 0 } };
}

fn add_gap(gap: Range, wanted: u64, out: &mut [FreeCandidate], count: &mut usize) -> Result<(), Error> {
    if gap.start >= gap.end { return Ok(()); }
    let Some(start) = align_up(gap.start) else { return Ok(()); };
    let Some(end) = start.checked_add(wanted) else { return Ok(()); };
    if end <= gap.end {
        *out.get_mut(*count).ok_or(Error::OutputTooSmall)? = FreeCandidate { gap, allocate: Range { start, end } };
        *count += 1;
    }
    Ok(())
}

pub fn free_candidates(s: &Snapshot<'_>, wanted: u64, out: &mut [FreeCandidate]) -> Result<usize, Error> {
    s.validate()?;
    if wanted == 0 || wanted % ALIGN != 0 { return Err(Error::InvalidSize); }
    let mut order = [0usize; ENTRIES];
    for (i, slot) in order[..s.parts.len()].iter_mut().enumerate() { *slot = i; }
    order[..s.parts.len()].sort_unstable_by_key(|&i| s.parts[i].range.start);
    let mut previous = s.usable.start;
    let mut count = 0;
    for &i in &order[..s.parts.len()] {
        let p = s.parts[i];
        add_gap(Range { start: previous, end: p.range.start }, wanted, out, &mut count)?;
        previous = p.range.end;
    }
    add_gap(Range { start: previous, end: s.usable.end }, wanted, out, &mut count)?;
    Ok(count)
}

use super::policy::{DUNIT_SYSTEM_TYPE_GUID, DUNIT_DATA_TYPE_GUID};

// Only ordinary filesystem/data partitions may be explicitly replaced.
// Unknown, firmware, reserved, recovery, swap and volume-manager roles fail closed.
const BASIC_DATA: [u8;16] = [0xa2,0xa0,0xd0,0xeb,0xe5,0xb9,0x33,0x44,0x87,0xc0,0x68,0xb6,0xb7,0x26,0x99,0xc7];
const LINUX_DATA: [u8;16] = [0xaf,0x3d,0xc6,0x0f,0x83,0x84,0x72,0x47,0x8e,0x79,0x3d,0x69,0xd8,0x47,0x7d,0xe4];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    Existing { index: u32, guid: [u8;16], range: Range },
    Free { gap: Range, blocks: u64 },
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role { Esp, System, Data }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NewPartition {
    pub role: Role,
    pub index: u32,
    pub guid: [u8;16],
    pub range: Range,
}
impl NewPartition {
    pub fn kind(self) -> [u8;16] {
        match self.role { Role::Esp => ESP_TYPE_GUID, Role::System => DUNIT_SYSTEM_TYPE_GUID, Role::Data => DUNIT_DATA_TYPE_GUID }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Plan {
    pub disk_guid: [u8;16],
    pub disk_blocks: u64,
    pub usable: Range,
    pub target: Target,
    pub authorized_region: Range,
    pub replaced: Option<Partition>,
    pub partitions: [NewPartition;2],
    pub data: Option<NewPartition>,
    pub unused_prefix: Option<Range>,
}
fn spare_slot(used: &mut [bool;ENTRIES]) -> Result<u32, Error> {
    let i = used.iter().position(|&x| !x).ok_or(Error::NoSlot)?;
    used[i] = true;
    Ok(i as u32 + 1)
}

/// Native legacy two-partition layout. The production System/Data profile
/// has separate capacity and payload requirements and is not implied by this.
pub fn plan_legacy(
    s: &Snapshot<'_>, target: Target, esp_blocks: u64, min_root_blocks: u64,
    esp_guid: [u8;16], root_guid: [u8;16], protected: &[[u8;16]],
) -> Result<Plan, Error> {
    s.validate()?;
    if esp_blocks == 0 || esp_blocks % ALIGN != 0 || min_root_blocks == 0 { return Err(Error::InvalidSize); }
    // Existing Dunit roles would make the installed boot selector ambiguous.
    if s.parts.iter().any(|p| p.kind == DUNIT_SYSTEM_TYPE_GUID || p.kind == DUNIT_DATA_TYPE_GUID) {
        return Err(Error::ProtectedPartition);
    }
    for g in [esp_guid, root_guid] {
        if g == [0;16] || g == s.disk_guid || esp_guid == root_guid || s.parts.iter().any(|p| p.guid == g) {
            return Err(Error::GuidCollision);
        }
    }
    let (region, replaced) = match target {
        Target::Existing { index, guid, range } => {
            let p = s.part(index)?;
            if p.guid != guid || p.range != range { return Err(Error::StaleSelection); }
            if !matches!(p.kind, BASIC_DATA | LINUX_DATA) || p.attributes != 0 || protected.contains(&p.guid) {
                return Err(Error::ProtectedPartition);
            }
            (p.range, Some(p))
        }
        Target::Free { gap, blocks } => {
            let mut candidates = [FreeCandidate::EMPTY;ENTRIES+1];
            let n = free_candidates(s, blocks, &mut candidates)?;
            let found = candidates[..n].iter().find(|c| c.gap == gap).ok_or(Error::StaleSelection)?;
            (found.allocate, None)
        }
    };
    let start = align_up(region.start).ok_or(Error::InvalidRange)?;
    let root_start = start.checked_add(esp_blocks).ok_or(Error::InvalidRange)?;
    let esp = Range::checked(start, root_start)?;
    let root = Range::checked(root_start, region.end).map_err(|_| Error::TooSmall)?;
    if !region.contains(esp) || root.blocks().ok_or(Error::TooSmall)? < min_root_blocks {
        return Err(Error::TooSmall);
    }
    let mut used = [false;ENTRIES];
    for p in s.parts { used[(p.index - 1) as usize] = true; }
    let ei = spare_slot(&mut used)?;
    let si = match replaced { Some(old) => old.index, None => spare_slot(&mut used)? };
    Ok(Plan {
        disk_guid: s.disk_guid,
        disk_blocks: s.disk_blocks,
        usable: s.usable,
        target,
        authorized_region: region,
        replaced,
        partitions: [
            NewPartition { role: Role::Esp, index: ei, guid: esp_guid, range: esp },
            NewPartition { role: Role::System, index: si, guid: root_guid, range: root },
        ],
        data: None,
        unused_prefix: (region.start < start).then_some(Range { start: region.start, end: start }),
    })
}

/// Protected session layout uses the same canonical authorized extent, but
/// splits the legacy root extent into a fixed System image and separate Data.
pub fn plan_protected(
    s: &Snapshot<'_>, target: Target, esp_blocks: u64, system_blocks: u64,
    min_data: u64, max_data: u64, guids: [[u8;16];3], protected: &[[u8;16]],
) -> Result<Plan, Error> {
    let minimum = system_blocks.checked_add(min_data).ok_or(Error::InvalidSize)?;
    if system_blocks == 0 || system_blocks % ALIGN != 0 || min_data == 0 || min_data > max_data {
        return Err(Error::InvalidSize);
    }
    let mut result = plan_legacy(s, target, esp_blocks, minimum, guids[0], guids[1], protected)?;
    let data_guid = guids[2];
    if data_guid == [0;16] || data_guid == s.disk_guid || guids[..2].contains(&data_guid)
        || s.parts.iter().any(|p| p.guid == data_guid)
    { return Err(Error::GuidCollision); }
    let root = result.partitions[1].range;
    let data_start = root.start.checked_add(system_blocks).ok_or(Error::InvalidRange)?;
    let data_range = Range::checked(data_start, root.end)?;
    let count = data_range.blocks().ok_or(Error::TooSmall)?;
    if count < min_data || count > max_data { return Err(Error::InvalidSize); }
    let mut used = [false;ENTRIES];
    for p in s.parts { used[(p.index-1) as usize] = true; }
    for p in result.partitions { used[(p.index-1) as usize] = true; }
    let index = spare_slot(&mut used)?;
    result.partitions[1].range.end = data_start;
    result.data = Some(NewPartition { role: Role::Data, index, guid: data_guid, range: data_range });
    Ok(result)
}

impl Plan {
    pub fn entries(&self) -> impl Iterator<Item=NewPartition> {
        self.partitions.into_iter().chain(self.data)
    }
    /// Payload writes never include old ESP, GPT/MBR, or any preserved partition.
    pub fn permits_payload(&self, start: u64, blocks: u64) -> bool {
        let Some(end) = start.checked_add(blocks) else { return false; };
        let range = Range { start, end };
        self.entries().any(|p| p.range.contains(range))
    }

    /// Canonical GPT geometry: only both headers and sectors containing modified slots.
    pub fn permits_gpt_sector(&self, lba: u64) -> bool {
        if lba == 1 || lba == self.disk_blocks - 1 { return true; }
        self.entries().any(|p| {
            let i = u64::from(p.index - 1) / 4;
            lba == 2 + i || lba == self.disk_blocks - 33 + i
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const M: u64 = ALIGN;
    const TEN: u64 = 10240 * M;
    const ESP: u64 = 64 * M;
    const DISK: u64 = 12288 * M;
    fn r(start: u64, end: u64) -> Range { Range { start: start*M, end: end*M } }
    fn p(index: u32, kind: [u8;16], range: Range) -> Partition {
        Partition { index, kind, guid: [index as u8;16], range, attributes: 0 }
    }
    fn fixture() -> [Partition;3] {
        [p(12, LINUX_DATA, r(11264,11328)), p(1, ESP_TYPE_GUID, r(1,65)), p(4, BASIC_DATA, r(960,1024))]
    }
    fn snap(parts: &[Partition]) -> Snapshot<'_> {
        Snapshot { disk_guid:[99;16], disk_blocks: DISK, sector_bytes:512, entry_count:128,
            usable:Range{start:34,end:DISK-33}, parts }
    }
    fn plan(s:&Snapshot<'_>, target:Target) -> Result<Plan,Error> {
        plan_legacy(s,target,ESP,M,[90;16],[91;16],&[])
    }
    #[test]
    fn protected_exact_ten_gib_and_capacity_fences() {
        let parts=fixture(); let s=snap(&parts);
        let target=Target::Free{gap:r(1024,11264),blocks:TEN};
        let guids=[[90;16],[91;16],[92;16]];
        let out=plan_protected(&s,target,144*M,32*M,16*M,16384*M,guids,&[]).unwrap();
        assert_eq!(out.partitions[0].range,r(1024,1168));
        assert_eq!(out.partitions[1].range,r(1168,1200));
        let data=out.data.unwrap();
        assert_eq!(data.index,5);
        assert_eq!(data.range,r(1200,11264));
        assert_eq!(data.range.blocks(),Some(10064*M));
        assert_eq!(data.kind(),DUNIT_DATA_TYPE_GUID);
        assert!(out.permits_payload(data.range.start,10064*M));
        assert!(!out.permits_payload(data.range.end,1));
        assert!(out.permits_gpt_sector(3));
        assert_eq!(out.entries().count(),3);
        assert_eq!(plan_protected(&s,target,144*M,32*M,16*M,8192*M,guids,&[]),Err(Error::InvalidSize));
        assert_eq!(plan_protected(&s,target,144*M,32*M,16*M,16384*M,[[90;16],[91;16],[91;16]],&[]),Err(Error::GuidCollision));
    }

    #[test]
    fn exact_ten_gib_unallocated_and_neighbor_fence() {
        let parts=fixture(); let s=snap(&parts);
        let mut candidates=[FreeCandidate::EMPTY;4];
        assert_eq!(free_candidates(&s,TEN,&mut candidates), Ok(1));
        assert_eq!(candidates[0].gap,r(1024,11264));
        let out=plan(&s,Target::Free{gap:candidates[0].gap,blocks:TEN}).unwrap();
        assert_eq!(out.authorized_region,r(1024,11264));
        assert_eq!(out.partitions[0].index,2);
        assert_eq!(out.partitions[1].index,3);
        assert_eq!(out.partitions[0].range,r(1024,1088));
        assert_eq!(out.partitions[1].range,r(1088,11264));
        assert_eq!(out.partitions[0].kind(),ESP_TYPE_GUID);
        assert_eq!(out.partitions[1].kind(),DUNIT_SYSTEM_TYPE_GUID);
        assert!(out.permits_payload(1024*M,ESP));
        assert!(out.permits_payload(1088*M,(11264-1088)*M));
        for forbidden in [0,M,960*M,11264*M,u64::MAX] {
            assert!(!out.permits_payload(forbidden,1));
        }
        assert!(!out.permits_payload(1088*M-1,2));
        assert!(!out.permits_payload(1088*M,0));
        assert!(!out.permits_gpt_sector(0));
        assert!(out.permits_gpt_sector(1));
        assert!(out.permits_gpt_sector(DISK-1));
        assert!(out.permits_gpt_sector(2));
        assert!(!out.permits_gpt_sector(4));
    }
    #[test]
    fn selected_partition_preserves_index_replaces_guid() {
        let [a,b,c]=fixture(); let target=p(7,BASIC_DATA,r(1024,11264)); let parts=[a,b,c,target];
        let s=snap(&parts);
        let selected=Target::Existing{index:7,guid:target.guid,range:target.range};
        let out=plan(&s,selected).unwrap();
        assert_eq!(out.replaced,Some(target));
        assert_eq!(out.partitions[0].index,2);
        assert_eq!(out.partitions[1].index,7);
        assert_ne!(out.partitions[1].guid,target.guid);
        assert_eq!(out.authorized_region,target.range);
        assert_eq!(plan(&s,Target::Existing{index:7,guid:[42;16],range:target.range}),Err(Error::StaleSelection));
        assert_eq!(plan(&s,Target::Existing{index:7,guid:target.guid,range:r(1024,11263)}),Err(Error::StaleSelection));
        assert_eq!(plan(&s,Target::Free{gap:target.range,blocks:TEN}),Err(Error::StaleSelection));
    }
    #[test]
    fn protects_esp_special_and_existing_dunit_roles() {
        let [a,b,c]=fixture(); let parts=[a,b,c]; let s=snap(&parts);
        assert_eq!(plan(&s,Target::Existing{index:b.index,guid:b.guid,range:b.range}),Err(Error::ProtectedPartition));
        let mut target=p(7,BASIC_DATA,r(1024,11264)); target.attributes=1;
        let parts=[a,b,c,target];
        assert_eq!(plan(&snap(&parts),Target::Existing{index:7,guid:target.guid,range:target.range}),Err(Error::ProtectedPartition));
        target.attributes=0;
        let parts=[a,b,c,target];
        assert_eq!(plan_legacy(&snap(&parts),Target::Existing{index:7,guid:target.guid,range:target.range},ESP,M,[90;16],[91;16],&[target.guid]),Err(Error::ProtectedPartition));
        target.kind=DUNIT_DATA_TYPE_GUID;
        let parts=[a,b,c,target];
        assert_eq!(plan(&snap(&parts),Target::Existing{index:7,guid:target.guid,range:target.range}),Err(Error::ProtectedPartition));
    }
    #[test]
    fn invalid_alignment_overlaps_and_stale_free_space() {
        assert_eq!(Range::inclusive(1,u64::MAX),Err(Error::InvalidRange));
        let parts=fixture(); let s=snap(&parts);
        let mut out=[FreeCandidate::EMPTY;4];
        assert_eq!(free_candidates(&s,0,&mut out),Err(Error::InvalidSize));
        assert_eq!(free_candidates(&s,TEN+1,&mut out),Err(Error::InvalidSize));
        assert_eq!(free_candidates(&s,TEN+M,&mut out),Ok(0));
        assert_eq!(free_candidates(&s,TEN,&mut []),Err(Error::OutputTooSmall));
        let overlapping=p(7,BASIC_DATA,r(900,980));let parts=[parts[0],parts[1],parts[2],overlapping];
        assert_eq!(snap(&parts).validate(),Err(Error::InvalidSnapshot));
        assert_eq!(free_candidates(&snap(&parts),TEN,&mut out),Err(Error::InvalidSnapshot));
    }
}
