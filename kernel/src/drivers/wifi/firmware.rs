//! Structural checks for the Intel MVM TLV containers used by the listed PCI
//! candidates. Firmware authentication and device SRAM aperture validation
//! are responsibilities of the hardware transport.
//!
//! Container and section tags follow Linux iwlwifi fw/file.h and fw/paging.c.

const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_RECORDS: usize = 1024;
const HEADER_BYTES: usize = 88;
const TLV_HEADER_BYTES: usize = 8;
const MAGIC: u32 = 0x0a4c_5749;
const SEC_RT: u32 = 19;
const SEC_INIT: u32 = 20;
const PHY_SKU: u32 = 23;
const NUM_OF_CPU: u32 = 27;
const API_CHANGES_SET: u32 = 29;
const ENABLED_CAPABILITIES: u32 = 30;
const SCAN_CHANNELS: u32 = 31;
const PAGING: u32 = 32;
const FW_VERSION: u32 = 36;
const CMD_VERSIONS: u32 = 48;
const IML: u32 = 52;
const PNVM_HW_TYPE: u32 = 58;
const PNVM_VERSION: u32 = 62;
const PNVM_SKU: u32 = 64;
const MAX_PNVM_BLOCKS: usize = 32;
const ALIVE_COMMAND: u8 = 1;
const LEGACY_GROUP: u8 = 0;
const GEN2_ALIVE_VERSION: u8 = 6;
const GEN2_API: u32 = 77;
const API_WIFI_MCC_UPDATE: u64 = 1 << 9;
const API_ADAPTIVE_DWELL: u64 = 1 << 32;
const API_REGULATORY_NVM_INFO: u64 = 1 << 48;
const API_REDUCED_SCAN_CONFIG: u64 = 1 << 56;
const API_SCAN_EXT_CHAN_VER: u64 = 1 << 58;
const CAPA_LAR_SUPPORT: u32 = 1 << 1;
const CAPA_UMAC_SCAN: u32 = 1 << 2;
const CAPA_DQA_SUPPORT: u32 = 1 << 12;
// Capability word 1: Linux v6.15 fw/file.h, bits 40 and 48.
const CAPA_CDB_SUPPORT_WORD1: u32 = 1 << (40 - 32);
const CAPA_ULTRA_HB_CHANNELS_WORD1: u32 = 1 << (48 - 32);
// Linux v6.15 fw/file.h: capability 110 selects the MLD API in iwlmvm.
const CAPA_MLD_API_WORD3: u32 = 1 << (110 - 96);
const SCAN_REQUIRED_CAPABILITIES: [u32; 3] = [
    CAPA_LAR_SUPPORT | CAPA_UMAC_SCAN,
    (1 << (37 - 32)) | (1 << (50 - 32)), // SOC latency and Gen2 LTR.
    (1 << (67 - 64)) | (1 << (74 - 64)) | (1 << (75 - 64)) | (1 << (89 - 64)), // Coex, thermal, MCC.
];
const SCAN_REQUIRED_API: u64 = API_WIFI_MCC_UPDATE
    | API_ADAPTIVE_DWELL
    | API_REGULATORY_NVM_INFO
    | API_REDUCED_SCAN_CONFIG
    | API_SCAN_EXT_CHAN_VER;
// Opcode, group, command body version, response/notification body version.
const SCAN_VERSIONS: [[u8; 4]; 10] = [
    [0x98, 0x01, 1, 0],  // TX_ANT_CONFIGURATION_CMD
    [0x9b, 0x01, 6, 0],  // BT_CONFIG
    [0x01, 0x02, 2, 0],  // SOC_CONFIGURATION_CMD
    [0x04, 0x04, 1, 0],  // TEMP_REPORTING_THRESHOLDS_CMD
    [0x77, 0x01, 6, 0],  // DEVICE_POWER_CMD
    [0xc8, 0x01, 1, 5],  // MCC_UPDATE_CMD
    [0x0c, 0x01, 5, 0],  // SCAN_CFG_CMD
    [0xd2, 0x01, 4, 0],  // REPLY_BEACON_FILTERING_CMD
    [0x0d, 0x01, 15, 0], // SCAN_REQ_UMAC
    [0xc1, 0x00, 99, 4], // REPLY_RX_MPDU_CMD
];
// TX reply metadata is deliberately group 1 (LONG_GROUP), not the legacy
// group used to dispatch the RX packet. Linux v6.15 mvm/tx.c looks up the
// TX_CMD notification version in LONG_GROUP. SCD allocation is group 5.
const TX_LAYOUT_VERSIONS: [[u8; 4]; 2] = [
    [0x1c, 1, 9, 7], // TX_CMD / TX_RSP_API_S_VER_7
    [0x17, 5, 3, 2], // SCD_QUEUE_CONFIG_CMD / TX_QUEUE_CFG_RSP_API_S_VER_2
];
// Read-only evidence for later station command layouts. Linux v6.15
// fw/img.c maps a legacy command group to LONG_GROUP (1), but notification
// lookup uses its exact group. fw/file.h reserves version 99 as unknown.
#[derive(Clone, Copy)]
struct StationVersionSpec {
    name: &'static str,
    opcode: u8,
    group: u8,
    notification: bool,
}
const STATION_VERSIONS: [StationVersionSpec; 12] = [
    StationVersionSpec {name:"PHY_CONTEXT",opcode:0x08,group:1,notification:false},
    StationVersionSpec {name:"MAC_CONTEXT",opcode:0x28,group:1,notification:false},
    StationVersionSpec {name:"BINDING_CONTEXT",opcode:0x2b,group:1,notification:false},
    StationVersionSpec {name:"ADD_STA",opcode:0x18,group:1,notification:false},
    StationVersionSpec {name:"REMOVE_STA",opcode:0x19,group:1,notification:false},
    StationVersionSpec {name:"TIME_EVENT",opcode:0x29,group:1,notification:false},
    StationVersionSpec {name:"TIME_EVENT_NOTIF",opcode:0x2a,group:0,notification:true},
    StationVersionSpec {name:"TX_CMD",opcode:0x1c,group:1,notification:false},
    StationVersionSpec {name:"TX_NOTIF",opcode:0x1c,group:0,notification:true},
    StationVersionSpec {name:"SCD_QUEUE_CFG",opcode:0x1d,group:1,notification:false},
    StationVersionSpec {name:"SCD_QUEUE_CONFIG",opcode:0x17,group:5,notification:false},
    StationVersionSpec {name:"RLC_CONFIG",opcode:0x08,group:5,notification:false},
];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum VersionWitness {
    #[default]
    Missing,
    Version(u8),
    Unknown,
    Duplicate,
}

/// Layout evidence only: Linux v6.15 phy-ctxt.c and the independent iwx
/// implementation agree on the wide 32-byte PHY v4 layout with separately
/// configured RLC v2 for this tuple. Legacy non-UHB layouts disagree across
/// implementations; accepting either is not a station or TX permission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PhyLayoutWitness {
    V4WideSingleLmacRlc2,
}

/// Exact response layout evidence only; not permission to enable a queue.
/// API 77, single-frame TX response v7 and scheduler allocation response v2.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TxLayoutWitness {
    V7SingleFrameQueueV2,
}

const CPU_SEPARATOR: u32 = 0xffff_cccc;
const PAGING_SEPARATOR: u32 = 0xaaaa_bbbb;
const PAGE_BYTES: usize = 4096;
pub(crate) const GEN2_DRAM_ENTRIES: usize = 64;
pub(crate) const GEN2_SECTION_BYTES: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Layout {
    SeparateInit,
    Unified,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct FirmwareInfo {
    pub(super) api: u32,
    pub(super) build: u32,
    pub(super) runtime_sections: usize,
    pub(super) init_sections: usize,
    pub(super) paging_bytes: usize,
    pub(super) iml_bytes: Option<usize>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Error {
    TooLarge,
    Truncated,
    Header,
    Version,
    Metadata,
    Section,
    Layout,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Stage {
    Cpu0,
    Cpu1,
    Paging,
    End,
}

struct RuntimeSections {
    stage: Stage,
    cpu_sections: [usize; 2],
    paging_signature_section: bool,
    paging_bytes: usize,
    paging_sections: usize,
}

impl RuntimeSections {
    fn new() -> Self {
        Self {
            stage: Stage::Cpu0,
            cpu_sections: [0; 2],
            paging_signature_section: false,
            paging_bytes: 0,
            paging_sections: 0,
        }
    }

    fn add(&mut self, record: &[u8], layout: Layout) -> Result<(), Error> {
        let (offset, bytes) = section(record)?;
        match offset {
            CPU_SEPARATOR if bytes == [0; 4] => {
                self.stage = match self.stage {
                    Stage::Cpu0 if self.cpu_sections[0] != 0 => Stage::Cpu1,
                    Stage::Paging if layout == Layout::SeparateInit && self.paging_bytes != 0 => {
                        Stage::End
                    }
                    _ => return Err(Error::Layout),
                };
            }
            PAGING_SEPARATOR if bytes == [0; 4] => {
                if self.stage != Stage::Cpu1 || self.cpu_sections[1] == 0 {
                    return Err(Error::Layout);
                }
                self.stage = Stage::Paging;
            }
            CPU_SEPARATOR | PAGING_SEPARATOR => return Err(Error::Section),
            _ => match self.stage {
                Stage::Cpu0 => self.cpu_sections[0] += 1,
                Stage::Cpu1 => self.cpu_sections[1] += 1,
                Stage::Paging if !self.paging_signature_section && offset == 0 => {
                    self.paging_signature_section = true;
                    self.paging_sections += 1;
                }
                Stage::Paging if self.paging_signature_section => {
                    if bytes.len() % PAGE_BYTES != 0 {
                        return Err(Error::Section);
                    }
                    self.paging_bytes += bytes.len();
                    self.paging_sections += 1;
                }
                Stage::Paging | Stage::End => return Err(Error::Layout),
            },
        }
        Ok(())
    }
}

pub(super) fn inspect(bytes: &[u8], api: u32, layout: Layout) -> Result<FirmwareInfo, Error> {
    let (tlvs, build) = Tlvs::from_image(bytes, api)?;
    inspect_records(tlvs, api, build, layout, None)
}

fn inspect_records(
    mut tlvs: Tlvs<'_>,
    api: u32,
    build: u32,
    layout: Layout,
    mut gen2: Option<&mut Gen2Metadata>,
) -> Result<FirmwareInfo, Error> {
    let mut runtime = RuntimeSections::new();
    let mut init_sections = 0;
    let mut cpu_count = None;
    let mut paging = None;
    let mut version = None;
    let mut iml_bytes = None;

    while let Some((kind, record)) = tlvs.next_record()? {
        match kind {
            SEC_RT => {
                if gen2.is_some() && record.len() > GEN2_SECTION_BYTES + 4 {
                    return Err(Error::Section);
                }
                runtime.add(record, layout)?;
            }
            SEC_INIT => {
                let (offset, _) = section(record)?;
                if matches!(offset, CPU_SEPARATOR | PAGING_SEPARATOR) {
                    return Err(Error::Layout);
                }
                init_sections += 1;
            }
            IML if api == 89 => {
                // Linux fw/file.h names tag 52 IML; the Gen3 transport
                // stages exactly this nonempty payload in coherent DMA.
                if record.is_empty() || iml_bytes.replace(record.len()).is_some() {
                    return Err(Error::Metadata);
                }
            }
            NUM_OF_CPU => metadata(&mut cpu_count, record)?,
            PAGING => metadata(&mut paging, record)?,
            FW_VERSION => {
                if record.len() != 12 || version.is_some() {
                    return Err(Error::Metadata);
                }
                if le32(record) != api || le32(&record[4..]) != build {
                    return Err(Error::Version);
                }
                version = Some(api);
            }
            _ => {}
        }
        if let Some(metadata) = gen2.as_deref_mut() {
            metadata.accept(kind, record)?;
        }
    }

    if version.is_none() || cpu_count != Some(2) || paging.is_none() {
        return Err(Error::Metadata);
    }
    if !matches!(runtime.stage, Stage::Paging | Stage::End)
        || runtime.paging_bytes == 0
        || paging != Some(runtime.paging_bytes as u32)
        || (layout == Layout::SeparateInit) != (init_sections != 0)
    {
        return Err(Error::Layout);
    }
    if gen2.is_some()
        && (runtime.paging_sections > GEN2_DRAM_ENTRIES
            || runtime
                .cpu_sections
                .iter()
                .any(|&count| count > GEN2_DRAM_ENTRIES))
    {
        return Err(Error::Layout);
    }

    Ok(FirmwareInfo {
        api,
        build,
        runtime_sections: runtime.cpu_sections.iter().sum(),
        init_sections,
        paging_bytes: runtime.paging_bytes,
        iml_bytes,
    })
}

/// Read-only structural catalogue for the exact unfragmented SO/TY GF PNVM
/// format. Linux v6.15 fw/pnvm.c selects a block using device/ALIVE SKU,
/// CSR MAC and RF identities; this inspector never selects or loads a block.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct PnvmInfo {
    pub(super) blocks: usize,
    pub(super) sections: usize,
    pub(super) payload_bytes: usize,
}

pub(super) fn inspect_gf_pnvm(bytes: &[u8], ty: bool) -> Result<PnvmInfo, Error> {
    if bytes.len() > MAX_IMAGE_BYTES { return Err(Error::TooLarge); }
    let mut records = Tlvs { remaining: bytes, count: 0 };
    let mut ids = [[0u32;3];MAX_PNVM_BLOCKS];
    let mut result = PnvmInfo { blocks: 0, sections: 0, payload_bytes: 0 };
    let mut types = 0u8;
    let mut version = false;
    let mut sections = 0usize;
    let complete = |types: u8, version: bool, sections: usize| {
        types != 0 && version && sections == 2
    };
    while let Some((kind, record)) = records.next_record()? {
        match kind {
            PNVM_SKU => {
                if result.blocks != 0 && !complete(types, version, sections) { return Err(Error::Layout); }
                if record.len() != 12 || result.blocks == MAX_PNVM_BLOCKS { return Err(Error::Metadata); }
                let id = [le32(record),le32(&record[4..]),le32(&record[8..])];
                if id == [0;3] || ids[..result.blocks].contains(&id) { return Err(Error::Metadata); }
                ids[result.blocks] = id;
                result.blocks += 1;
                types = 0; version = false; sections = 0;
            }
            _ if result.blocks == 0 => return Err(Error::Layout),
            PNVM_HW_TYPE => {
                if record.len() != 12 || version || sections != 0 { return Err(Error::Metadata); }
                let mac = u16::from_le_bytes([record[0],record[1]]);
                let rf = u16::from_le_bytes([record[2],record[3]]);
                if rf != 0x10d { return Err(Error::Metadata); }
                let bit = match (ty,mac) {
                    (true,0x42) | (false,0x37) => 1,
                    (false,0x43) => 2,
                    _ => return Err(Error::Metadata),
                };
                if types & bit != 0 { return Err(Error::Metadata); }
                types |= bit;
            }
            PNVM_VERSION => {
                if record.len() != 4 || le32(record) == 0 || version || types == 0 || sections != 0 {
                    return Err(Error::Metadata);
                }
                version = true;
            }
            SEC_RT => {
                // Only the two documented unfragmented chunks in this GF
                // format. Data remains opaque; there is no address selection.
                if !version || sections >= 2 { return Err(Error::Layout); }
                let (_offset, data) = section(record)?;
                sections += 1;
                result.sections += 1;
                result.payload_bytes += data.len();
            }
            _ => return Err(Error::Layout),
        }
    }
    if result.blocks == 0 || !complete(types,version,sections) { return Err(Error::Layout); }
    Ok(result)
}

#[derive(Clone)]
struct Tlvs<'a> {
    remaining: &'a [u8],
    count: usize,
}

impl<'a> Tlvs<'a> {
    fn from_image(bytes: &'a [u8], api: u32) -> Result<(Self, u32), Error> {
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(Error::TooLarge);
        }
        let (header, remaining) = bytes
            .split_at_checked(HEADER_BYTES)
            .ok_or(Error::Truncated)?;
        if le32(header) != 0 || le32(&header[4..]) != MAGIC {
            return Err(Error::Header);
        }
        if le32(&header[72..]) != api {
            return Err(Error::Version);
        }
        Ok((
            Self {
                remaining,
                count: 0,
            },
            le32(&header[76..]),
        ))
    }

    fn next_record(&mut self) -> Result<Option<(u32, &'a [u8])>, Error> {
        if self.remaining.is_empty() {
            return Ok(None);
        }
        self.count += 1;
        if self.count > MAX_RECORDS {
            return Err(Error::TooLarge);
        }
        let (header, tail) = self
            .remaining
            .split_at_checked(TLV_HEADER_BYTES)
            .ok_or(Error::Truncated)?;
        let length = le32(&header[4..]) as usize;
        let padded = length.checked_add(3).ok_or(Error::Truncated)? & !3;
        let (record, rest) = tail.split_at_checked(padded).ok_or(Error::Truncated)?;
        self.remaining = rest;
        Ok(Some((le32(header), &record[..length])))
    }
}

#[derive(Default)]
struct Gen2Metadata {
    phy_config: Option<u32>,
    alive_version: Option<u8>,
    api: u64,
    capabilities: [u32; 4],
    scan_channels: Option<u32>,
    scan_versions: u16,
    incompatible_scan_version: bool,
    tx_layout_versions: u8,
    incompatible_tx_layout_version: bool,
    station_versions: [VersionWitness; STATION_VERSIONS.len()],
}

impl Gen2Metadata {
    fn accept(&mut self, kind: u32, record: &[u8]) -> Result<(), Error> {
        match kind {
            PHY_SKU => metadata(&mut self.phy_config, record),
            SCAN_CHANNELS => metadata(&mut self.scan_channels, record),
            API_CHANGES_SET | ENABLED_CAPABILITIES => {
                if record.len() != 8 {
                    return Err(Error::Metadata);
                }
                let word = le32(record);
                let bits = le32(&record[4..]);
                if kind == API_CHANGES_SET {
                    if word < 2 {
                        self.api |= u64::from(bits) << (word * 32);
                    }
                } else if let Some(value) = self.capabilities.get_mut(word as usize) {
                    *value |= bits;
                }
                Ok(())
            }
            CMD_VERSIONS => {
                if record.len() % 4 != 0 {
                    return Err(Error::Metadata);
                }
                for entry in record.chunks_exact(4) {
                    if entry[..2] == [ALIVE_COMMAND, LEGACY_GROUP]
                        && self.alive_version.replace(entry[3]).is_some()
                    {
                        return Err(Error::Metadata);
                    }
                    for (spec, witness) in STATION_VERSIONS.iter().zip(&mut self.station_versions) {
                        if entry[..2] == [spec.opcode, spec.group] {
                            let version = entry[if spec.notification { 3 } else { 2 }];
                            *witness = match *witness {
                                VersionWitness::Missing if version == 99 => VersionWitness::Unknown,
                                VersionWitness::Missing => VersionWitness::Version(version),
                                _ => VersionWitness::Duplicate,
                            };
                        }
                    }
                    if let Some(index) = TX_LAYOUT_VERSIONS.iter().position(|v| v[..2] == entry[..2]) {
                        let bit = 1 << index;
                        self.incompatible_tx_layout_version |=
                            TX_LAYOUT_VERSIONS[index] != entry || self.tx_layout_versions & bit != 0;
                        self.tx_layout_versions |= bit;
                    }
                    if let Some(index) = SCAN_VERSIONS
                        .iter()
                        .position(|item| item[..2] == entry[..2])
                    {
                        let bit = 1 << index;
                        self.incompatible_scan_version |=
                            SCAN_VERSIONS[index] != entry || self.scan_versions & bit != 0;
                        self.scan_versions |= bit;
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn station_command(&self, opcode: u8, group: u8) -> VersionWitness {
        STATION_VERSIONS.iter().zip(self.station_versions)
            .find_map(|(spec, witness)| (!spec.notification && spec.opcode == opcode && spec.group == group).then_some(witness))
            .unwrap_or(VersionWitness::Missing)
    }

    fn phy_layout_witness(&self) -> Option<PhyLayoutWitness> {
        (self.supports_passive_scan()
            && self.station_command(0x08, 1) == VersionWitness::Version(4)
            && self.station_command(0x08, 5) == VersionWitness::Version(2)
            && self.capabilities[1] & CAPA_ULTRA_HB_CHANNELS_WORD1 != 0
            && self.capabilities[1] & CAPA_CDB_SUPPORT_WORD1 == 0)
            .then_some(PhyLayoutWitness::V4WideSingleLmacRlc2)
    }

    fn tx_layout_witness(&self) -> Option<TxLayoutWitness> {
        (self.tx_layout_versions == (1 << TX_LAYOUT_VERSIONS.len()) - 1
            && !self.incompatible_tx_layout_version)
            .then_some(TxLayoutWitness::V7SingleFrameQueueV2)
    }

    fn supports_passive_scan(&self) -> bool {
        self.scan_channels == Some(67)
            && self.scan_versions == (1 << SCAN_VERSIONS.len()) - 1
            && !self.incompatible_scan_version
            && self.api & SCAN_REQUIRED_API == SCAN_REQUIRED_API
            && self.capabilities[0] & CAPA_DQA_SUPPORT == 0
            && self
                .capabilities
                .into_iter()
                .zip(SCAN_REQUIRED_CAPABILITIES)
                .all(|(present, required)| present & required == required)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Gen2Image {
    Lmac,
    Umac,
    Virtual,
}

pub(crate) struct Gen2Section<'a> {
    pub(crate) image: Gen2Image,
    pub(crate) data: &'a [u8],
}

#[derive(Clone)]
pub(crate) struct Gen2Sections<'a> {
    tlvs: Tlvs<'a>,
    image: Gen2Image,
    phy_config: u32,
    nvm_v4: bool,
    lar_supported: bool,
    passive_scan: bool,
    phy_layout: Option<PhyLayoutWitness>,
    tx_layout: Option<TxLayoutWitness>,
    mld_api_advertised: bool,
    station_versions: [VersionWitness; STATION_VERSIONS.len()],
}

impl Gen2Sections<'_> {
    pub(crate) fn phy_config(&self) -> u32 {
        self.phy_config
    }

    pub(crate) fn nvm_v4(&self) -> bool {
        self.nvm_v4
    }

    pub(crate) fn lar_supported(&self) -> bool {
        self.lar_supported
    }

    pub(crate) fn supports_passive_scan(&self) -> bool {
        self.passive_scan
    }

    /// Read-only metadata; does not encode or send PHY/RLC commands.
    pub(crate) fn phy_layout_witness(&self) -> Option<PhyLayoutWitness> {
        self.phy_layout
    }

    /// Immutable TX and scheduler response layout evidence; not authorization
    /// to allocate a hardware queue or to associate.
    pub(crate) fn tx_layout_witness(&self) -> Option<TxLayoutWitness> {
        self.tx_layout
    }

    /// The reference drivers select a different station API via this bit.
    /// No assumption is made that any MLD command body is implemented here.
    pub(crate) fn mld_api_advertised(&self) -> bool {
        self.mld_api_advertised
    }

    /// Immutable metadata witnesses; none of these imply a supported TX or
    /// association body, and they remain available after iterating DMA sections.
    pub(crate) fn station_versions(&self) -> impl Iterator<Item=(&'static str, VersionWitness)> + '_ {
        STATION_VERSIONS.iter().zip(self.station_versions).map(|(spec, witness)|(spec.name, witness))
    }
}

impl<'a> Iterator for Gen2Sections<'a> {
    type Item = Gen2Section<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        // The constructor validates every TLV and each runtime section before
        // lending references into this immutable image.
        while let Some((kind, record)) = self.tlvs.next_record().expect("validated firmware TLV") {
            if kind != SEC_RT {
                continue;
            }
            match le32(record) {
                CPU_SEPARATOR => self.image = Gen2Image::Umac,
                PAGING_SEPARATOR => self.image = Gen2Image::Virtual,
                _ => {
                    return Some(Gen2Section {
                        image: self.image,
                        data: &record[4..],
                    })
                }
            }
        }
        None
    }
}

/// Validate a unified AX200/AX201 image before exposing any borrowed DMA data.
/// The paging region starts with the firmware's CSS section.
pub(crate) fn gen2_sections(bytes: &[u8], api: u32) -> Result<Gen2Sections<'_>, Error> {
    if api != GEN2_API {
        return Err(Error::Version);
    }
    let (tlvs, build) = Tlvs::from_image(bytes, api)?;
    let mut metadata = Gen2Metadata::default();
    inspect_records(
        tlvs.clone(),
        api,
        build,
        Layout::Unified,
        Some(&mut metadata),
    )?;
    if metadata.alive_version != Some(GEN2_ALIVE_VERSION) {
        return Err(Error::Version);
    }
    let phy_config = metadata.phy_config.ok_or(Error::Metadata)?;
    Ok(Gen2Sections {
        tlvs,
        image: Gen2Image::Lmac,
        phy_config,
        nvm_v4: metadata.api & API_REGULATORY_NVM_INFO != 0,
        lar_supported: metadata.capabilities[0] & CAPA_LAR_SUPPORT != 0,
        passive_scan: metadata.supports_passive_scan(),
        phy_layout: metadata.phy_layout_witness(),
        tx_layout: metadata.tx_layout_witness(),
        mld_api_advertised: metadata.capabilities[3] & CAPA_MLD_API_WORD3 != 0,
        station_versions: metadata.station_versions,
    })
}

fn metadata(slot: &mut Option<u32>, record: &[u8]) -> Result<(), Error> {
    if slot.is_some() || record.len() != 4 {
        return Err(Error::Metadata);
    }
    *slot = Some(le32(record));
    Ok(())
}

fn section(record: &[u8]) -> Result<(u32, &[u8]), Error> {
    let (header, bytes) = record.split_at_checked(4).ok_or(Error::Section)?;
    let offset = le32(header);
    if bytes.is_empty() || offset.checked_add(bytes.len() as u32).is_none() {
        return Err(Error::Section);
    }
    Ok((offset, bytes))
}

fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}
