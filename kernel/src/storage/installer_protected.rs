//! Explicit protected installed-session payload. Only immutable boot-module
//! files are accepted. Manifest digests bind the three sections to the trusted
//! live medium; they are not publisher signatures.
use super::{payload, bios_payload, verify_payload, zeroed_buffer, InstallError, BLOCK_SIZE, ESP_START, GPT_TRAILING_BLOCKS, make_guid};
use super::super::{gpt, policy, installed_session, boot_disk::SystemPartition};
use crate::drivers::block::{self, BlockDeviceInfo};
use crate::fs::dunitfs::{PreparedSeededV3, V3_MAX_BLOCKS};
use crate::sync::OnceCell;

pub(super) const ESP_BYTES: usize = 144 * 1024 * 1024;
pub(super) const SYSTEM_BYTES: usize = 32 * 1024 * 1024;
const SEED_BYTES: usize = 1024 * 256;
pub(super) const MIN_DATA_BLOCKS: u64 = 16 * 1024 * 1024 / BLOCK_SIZE as u64;
pub(super) const ESP_BLOCKS: u64 = (ESP_BYTES / BLOCK_SIZE) as u64;
pub(super) const SYSTEM_BLOCKS: u64 = (SYSTEM_BYTES / BLOCK_SIZE) as u64;
pub(super) const MAX_DATA_BLOCKS: u64 = V3_MAX_BLOCKS;

#[derive(Clone, Copy)]
pub(super) struct Payload {
    pub esp: &'static [u8],
    pub system: &'static [u8],
    pub seed: &'static [u8],
}
const MANIFEST: &str = "/assets/installer/protected.manifest";
const SYSTEM: &str = "/assets/installer/protected-system.img";
const SEED: &str = "/assets/installer/protected-data.seed";

/// Does not fall back to legacy if any protected asset is present but invalid.
/// Cached verification is safe because the trusted boot modules are immutable.
pub(super) fn load() -> Result<Option<Payload>, InstallError> {
    static VALIDATED: OnceCell<Result<Option<Payload>, InstallError>> = OnceCell::new();
    if let Some(result) = VALIDATED.get() { return *result; }
    let result = read_and_verify();
    let _ = VALIDATED.set(result);
    result
}

fn read_and_verify() -> Result<Option<Payload>, InstallError> {
    let rd = crate::initrd::get_initrd().ok_or(InstallError::PayloadUnavailable)?;
    let mut sections = [None;3];
    for file in rd.entries() {
        let i = match file.name.as_str() {
            MANIFEST => 0, SYSTEM => 1, SEED => 2, _ => continue,
        };
        if sections[i].replace(file.data).is_some() { return Err(InstallError::InvalidPayload); }
    }
    if sections.iter().all(Option::is_none) {
        // The dedicated UEFI-only bundle has a 144 MiB installed-rescue
        // ESP and deliberately omits the legacy BIOS companion. Losing all
        // three assets must not turn it into a legacy writable root install.
        if payload().is_some_and(|p|p.len()==ESP_BYTES) && bios_payload().is_none(){
            return Err(InstallError::InvalidPayload);
        }
        return Ok(None);
    }
    let [Some(manifest), Some(system), Some(seed)] = sections else { return Err(InstallError::InvalidPayload); };
    let esp = payload().ok_or(InstallError::PayloadUnavailable)?;
    let contents = [(esp,ESP_BYTES),(system,SYSTEM_BYTES),(seed,SEED_BYTES)];
    if manifest.len()!=512 || &manifest[..17]!=b"DUNITPBCINSTALL1\0" ||
        manifest[17..24].iter().chain(&manifest[144..]).any(|&b|b!=0)
    { return Err(InstallError::InvalidPayload); }
    for (i,(bytes,size)) in contents.into_iter().enumerate() {
        if bytes.len()!=size || u64::from_le_bytes(manifest[24+8*i..32+8*i].try_into().unwrap()) != size as u64
            || crate::entropy::sha256(bytes).as_slice()!=&manifest[48+32*i..80+32*i] {
            return Err(InstallError::InvalidPayload);
        }
    }
    Ok(Some(Payload{esp,system,seed}))
}

#[derive(Clone, Copy)]
pub(super) struct WholePlan {
    pub disk_guid: [u8;16],
    pub partitions: [gpt::PartitionSpec<'static>;3],
}
impl WholePlan {
    pub(super) fn new(device: BlockDeviceInfo) -> Result<Self, InstallError> {
        let data_start = ESP_START+ESP_BLOCKS+SYSTEM_BLOCKS;
        let end = device.blocks.checked_sub(GPT_TRAILING_BLOCKS).ok_or(InstallError::DiskTooSmall)?;
        let data_blocks = end.checked_add(1).and_then(|v|v.checked_sub(data_start)).ok_or(InstallError::DiskTooSmall)?;
        if data_blocks < MIN_DATA_BLOCKS || data_blocks > MAX_DATA_BLOCKS {
            return Err(InstallError::ProtectedCapacity);
        }
        let nonce=unsafe{core::arch::x86_64::_rdtsc()}^device.blocks;
        let spec = |role, first_lba, last_lba, tag, name| gpt::PartitionSpec {
            type_guid:role, unique_guid:make_guid(nonce,tag), first_lba,last_lba,attributes:0,name,
        };
        Ok(Self{disk_guid:make_guid(nonce,0),partitions:[
            spec(policy::ESP_TYPE_GUID,ESP_START,ESP_START+ESP_BLOCKS-1,1,"DUNIT-ESP"),
            spec(policy::DUNIT_SYSTEM_TYPE_GUID,ESP_START+ESP_BLOCKS,data_start-1,2,"DUNIT-SYSTEM"),
            spec(policy::DUNIT_DATA_TYPE_GUID,data_start,end,3,"DUNIT-DATA"),
        ]})
    }
}

// Construct the exact candidate identity for boot-contract verification before
// publishing GPT. This does not select or mount through the live namespace.
fn selected(device: BlockDeviceInfo, system: gpt::PartitionSpec<'_>, data: gpt::PartitionSpec<'_>) -> SystemPartition {
    let make = |spec:gpt::PartitionSpec<'_>| {
        let mut p=gpt::Partition::empty();
        p.type_guid=spec.type_guid; p.unique_guid=spec.unique_guid;
        p.first_lba=spec.first_lba; p.last_lba=spec.last_lba; p.attributes=spec.attributes;
        p
    };
    SystemPartition{device,partition:make(system),data:Ok(make(data))}
}

/// Prepare all allocation and validate exact lengths before any writes. Caller
/// owns the approved extent and stale-GPT check, and publishes the GPT only
/// after this succeeds. No temporary live mount or authority is granted.
pub(super) fn write_and_verify(
    device:BlockDeviceInfo, payload:Payload, esp:gpt::PartitionSpec<'_>,
    system:gpt::PartitionSpec<'_>, data:gpt::PartitionSpec<'_>,
    recheck:impl FnOnce()->Result<(),InstallError>,
) -> Result<(),InstallError> {
    let blocks = |p:gpt::PartitionSpec<'_>|p.last_lba.checked_sub(p.first_lba).and_then(|v|v.checked_add(1));
    if blocks(esp)!=Some(ESP_BLOCKS) || blocks(system)!=Some(SYSTEM_BLOCKS)
        || data.first_lba!=system.last_lba.checked_add(1).ok_or(InstallError::InvalidPayload)?
        || system.first_lba!=esp.last_lba.checked_add(1).ok_or(InstallError::InvalidPayload)?
        || data.last_lba>=device.blocks
    {return Err(InstallError::InvalidPayload);}
    let count=blocks(data).filter(|n|(MIN_DATA_BLOCKS..=MAX_DATA_BLOCKS).contains(n)).ok_or(InstallError::ProtectedCapacity)?;
    let mut fs=PreparedSeededV3::new(device,data.first_lba,count,payload.seed)
        .map_err(|e|InstallError::from_fs(e,InstallError::FormatFailed))?;
    let mut scratch=zeroed_buffer(block::BLOCK_DMA_BUFFER_BYTES,InstallError::MetadataMemory)?;
    recheck()?;
    fs.write_and_verify().map_err(|e|InstallError::from_fs(e,InstallError::FormatFailed))?;
    for (part,bytes) in [(esp,payload.esp),(system,payload.system)] {
        if block::write_block(device.name,part.first_lba,bytes).ok()!=Some(bytes.len()){
            return Err(InstallError::WriteFailed);
        }
    }
    block::write_barrier(device.name).map_err(|_|InstallError::SyncFailed)?;
    for (part,bytes) in [(esp,payload.esp),(system,payload.system)] {
        if !verify_payload::matches_blocks(part.first_lba,BLOCK_SIZE,bytes,&mut scratch,
            |lba,out|block::read_block(device.name,lba,out).ok()) {
            return Err(InstallError::VerifyFailed);
        }
    }
    drop(fs);
    installed_session::verify_protected_candidate(selected(device,system,data))
        .map_err(|reason|{crate::serial_write("[INSTALL-PROTECTED] ");crate::serial_write(reason);crate::serial_write("\r\n");InstallError::VerifyFailed})?;
    crate::serial_write("[INSTALL-PROTECTED] full ESP, System and Data verified\r\n");
    Ok(())
}
