//! UEFI-only preservation install. Planning is read-only and confirmation
//! consumes a single exact raw GPT snapshot. Neighbor payloads and PMBR are
//! never written. Selected target content is explicitly destructive.
use super::{protected, payload, make_guid, zeroed_buffer, verify_payload, boot_mode, InstallError, BLOCK_SIZE};
use super::super::{gpt, preserve_plan as plan};
use super::super::gpt::preserve::{self, RawGpt, ENTRY_BYTES};
use crate::drivers::block::{self, BlockDeviceInfo, BlockDurability};
use crate::fs::dunitfs::{self, PreparedFormat};
use crate::fs::vfs::VirtualFileSystem;
use crate::sync::SpinLock;
use alloc::vec::Vec;

const ENTRY_BLOCKS: u64 = (ENTRY_BYTES / BLOCK_SIZE) as u64;
#[derive(Clone, Copy)]
pub(crate) enum Request { Partition(u32), Free { mib: u64, start: Option<u64> } }
#[derive(Clone, Copy, Debug)]
pub(crate) enum Error {
    Unsupported, Gpt, InvalidSelection, Plan(plan::Error), NoPending, Stale,
    DuplicateDisk, Busy, Memory, Payload, Fs, Io, Verification, GptCommitRestored,
    GptCommitUncertain, Mount, Whole(InstallError),
}
impl Error {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Unsupported => "preserving install requires a writable 512-byte-sector disk with durable writes and no mounted DunitFS",
            Self::Gpt => "requires matching standard primary/backup GPT and protective MBR",
            Self::InvalidSelection => "invalid partition, free extent or requested MiB",
            Self::Plan(plan::Error::ProtectedPartition) => "selected partition is protected or existing Dunit roles are present",
            Self::Plan(plan::Error::NoSlot) => "not enough empty GPT entries",
            Self::Plan(plan::Error::TooSmall) => "selected extent is too small",
            Self::Plan(_) => "invalid or stale partition plan",
            Self::NoPending => "no current preserving plan; preview first",
            Self::Stale => "disk or GPT changed since preview; no GPT commit",
            Self::DuplicateDisk => "ambiguous duplicate disk GUID",
            Self::Busy => "another installer plan is active",
            Self::Memory => "not enough installer memory",
            Self::Payload => "invalid installer ESP payload",
            Self::Fs => "target filesystem format failed",
            Self::Io => "target write or durability barrier failed",
            Self::Verification => "target payload verification failed",
            Self::GptCommitRestored => "GPT commit failed; original GPT restored (selected content may be lost)",
            Self::GptCommitUncertain => "GPT commit failed; original GPT restoration could not be verified",
            Self::Mount => "installation committed but new filesystem could not be mounted",
            Self::Whole(error) => error.as_str(),
        }
    }
}

struct Raw {
    mbr: [u8;BLOCK_SIZE],
    primary: [u8;BLOCK_SIZE],
    backup: [u8;BLOCK_SIZE],
    a: Vec<u8>,
    b: Vec<u8>,
}
impl Raw {
    fn new() -> Result<Self,Error> {
        Ok(Self {
            mbr:[0;BLOCK_SIZE], primary:[0;BLOCK_SIZE], backup:[0;BLOCK_SIZE],
            a: buffer(ENTRY_BYTES)?, b: buffer(ENTRY_BYTES)?,
        })
    }
    fn view(&self) -> RawGpt<'_> {
        RawGpt { mbr:&self.mbr, primary_header:&self.primary, backup_header:&self.backup,
            primary_entries:&self.a, backup_entries:&self.b }
    }
    fn read(&mut self, device:BlockDeviceInfo) -> Result<(),Error> {
        read_exact(device,0,&mut self.mbr)?;
        read_exact(device,1,&mut self.primary)?;
        read_exact(device,device.blocks-1,&mut self.backup)?;
        for (i,(a,b)) in self.a.chunks_exact_mut(BLOCK_SIZE).zip(self.b.chunks_exact_mut(BLOCK_SIZE)).enumerate() {
            read_exact(device,2+i as u64,a)?;
            read_exact(device,device.blocks-1-ENTRY_BLOCKS+i as u64,b)?;
        }
        Ok(())
    }
}
fn buffer(n:usize) -> Result<Vec<u8>,Error> {
    zeroed_buffer(n,InstallError::MetadataMemory).map_err(|_|Error::Memory)
}
fn read_exact(device:BlockDeviceInfo,lba:u64,out:&mut[u8])->Result<(),Error>{
    if block::read_block(device.name,lba,out).ok()!=Some(out.len()) { Err(Error::Io) } else { Ok(()) }
}
fn write_exact(device:BlockDeviceInfo,lba:u64,data:&[u8])->Result<(),Error>{
    if block::write_block(device.name,lba,data).ok()!=Some(data.len()) { Err(Error::Io) } else { Ok(()) }
}
fn barrier(device:BlockDeviceInfo)->Result<(),Error>{block::write_barrier(device.name).map_err(|_|Error::Io)}
fn check_device(device:BlockDeviceInfo)->Result<(),Error>{
    if boot_mode(device).is_err() || device.blocks < 67 || dunitfs::is_mounted()
        || !matches!(block::durability(device.name),Ok(BlockDurability::OnWrite|BlockDurability::Explicit))
    { return Err(Error::Unsupported); }
    Ok(())
}
fn check_duplicate(device:BlockDeviceInfo,guid:[u8;16])->Result<(),Error>{
    let mut devices=[None;8];
    let count=block::snapshot(&mut devices);
    for other in devices[..count].iter().flatten().copied(){
        if other.name!=device.name && gpt::read(other).is_ok_and(|t|t.disk_guid==guid){
            return Err(Error::DuplicateDisk);
        }
    }
    Ok(())
}
struct Pending {
    owner: Option<u64>,
    device: BlockDeviceInfo,
    original: Raw,
    entries: Vec<u8>,
    primary: [u8;BLOCK_SIZE],
    backup: [u8;BLOCK_SIZE],
    plan: plan::Plan,
}
static PENDING:SpinLock<Option<Pending>>=SpinLock::new(None);
fn owner()->Option<u64>{crate::process::with_current_process(|process|process.pid.0)}
pub(crate) fn cancel(){
    let current=owner();
    let mut pending=PENDING.lock();
    if pending.as_ref().is_some_and(|p|p.owner==current){*pending=None;}
    drop(pending);
    let mut whole=WHOLE_PENDING.lock();
    if whole.as_ref().is_some_and(|p|p.owner==current){*whole=None;}
}

/// Produce and retain an exact read-only plan. A failed or new preview
/// invalidates any earlier one. Explicit confirmation is a separate command.
pub(crate) fn preview(device:BlockDeviceInfo,request:Request)->Result<plan::Plan,Error>{
    cancel();
    check_device(device)?;
    let protected=protected::load().map_err(Error::Whole)?;
    let esp=payload().filter(|p|!p.is_empty()&&p.len()%BLOCK_SIZE==0).ok_or(Error::Payload)?;
    let mut original=Raw::new()?;
    original.read(device)?;
    let table=preserve::table(device,&original.view()).map_err(|_|Error::Gpt)?;
    check_duplicate(device,table.disk_guid)?;
    let mut parts=Vec::new();
    parts.try_reserve_exact(table.partition_count).map_err(|_|Error::Memory)?;
    for p in table.partitions.iter().flatten(){
        parts.push(plan::Partition{index:p.index,kind:p.type_guid,guid:p.unique_guid,
            range:plan::Range::inclusive(p.first_lba,p.last_lba).map_err(Error::Plan)?,attributes:p.attributes});
    }
    let snapshot=plan::Snapshot{disk_guid:table.disk_guid,disk_blocks:device.blocks,
        sector_bytes:BLOCK_SIZE as u32,entry_count:128,
        usable:plan::Range::inclusive(table.first_usable_lba,table.last_usable_lba).map_err(Error::Plan)?,parts:&parts};
    let target=match request {
        Request::Partition(index)=>{
            let p=parts.iter().find(|p|p.index==index).ok_or(Error::InvalidSelection)?;
            plan::Target::Existing{index,guid:p.guid,range:p.range}
        }
        Request::Free{mib,start}=>{
            let blocks=mib.checked_mul(plan::ALIGN).ok_or(Error::InvalidSelection)?;
            let mut candidates=[plan::FreeCandidate::EMPTY;129];
            let n=plan::free_candidates(&snapshot,blocks,&mut candidates).map_err(Error::Plan)?;
            let hit=candidates[..n].iter().find(|c|start.is_none_or(|v|c.allocate.start==v)).ok_or(Error::InvalidSelection)?;
            plan::Target::Free{gap:hit.gap,blocks}
        }
    };
    let seed=unsafe{core::arch::x86_64::_rdtsc()}^device.blocks;
    let chosen=if protected.is_some(){
        plan::plan_protected(&snapshot,target,protected::ESP_BLOCKS,protected::SYSTEM_BLOCKS,
            protected::MIN_DATA_BLOCKS,protected::MAX_DATA_BLOCKS,
            [make_guid(seed,1),make_guid(seed,2),make_guid(seed,3)],&[])
    }else{
        plan::plan_legacy(&snapshot,target,(esp.len()/BLOCK_SIZE) as u64,2048,
            make_guid(seed,1),make_guid(seed,2),&[])
    }.map_err(Error::Plan)?;
    let mut placements=Vec::new();
    placements.try_reserve_exact(3).map_err(|_|Error::Memory)?;
    for part in chosen.entries() { placements.push((part.index,to_spec(part))); }
    let raw_target=match chosen.replaced {
        Some(p)=>preserve::Target::Existing{index:p.index,unique_guid:p.guid},
        None=>preserve::Target::Free{first_lba:chosen.authorized_region.start,last_lba:chosen.authorized_region.end-1},
    };
    let mut entries=buffer(ENTRY_BYTES)?;
    let(mut primary,mut backup)=([0;BLOCK_SIZE],[0;BLOCK_SIZE]);
    preserve::prepare(device,&original.view(),raw_target,&placements,&mut entries,&mut primary,&mut backup).map_err(|_|Error::Gpt)?;
    drop(parts);
    let current=owner();
    let mut pending=PENDING.lock();
    if pending.is_some() || WHOLE_PENDING.lock().is_some(){return Err(Error::Busy)}
    *pending=Some(Pending{owner:current,device,original,entries,primary,backup,plan:chosen});
    Ok(chosen)
}

fn to_spec(p:plan::NewPartition)->gpt::PartitionSpec<'static>{
    gpt::PartitionSpec{type_guid:p.kind(),unique_guid:p.guid,first_lba:p.range.start,
        last_lba:p.range.end-1,attributes:0,name:match p.role{
            plan::Role::Esp=>"DUNIT-ESP",plan::Role::System=>"DUNIT-SYSTEM",plan::Role::Data=>"DUNIT-DATA",
        }}
}

fn same_device(a:BlockDeviceInfo,b:BlockDeviceInfo)->bool{
    a.name==b.name && a.driver==b.driver && a.block_size==b.block_size && a.blocks==b.blocks && a.readonly==b.readonly
}
fn candidate_view<'a>(p:&'a Pending)->RawGpt<'a>{
    RawGpt{mbr:&p.original.mbr,primary_header:&p.primary,backup_header:&p.backup,primary_entries:&p.entries,backup_entries:&p.entries}
}
/// Write only exact changed GPT sectors, preserving original PMBR and every
/// other entry byte. Backup is published first, then primary. Rollback uses
/// the same fenced write set and never claims restoration of selected data.
fn write_copy(p:&Pending,backup:bool,restore:bool)->Result<(),Error>{
    let device=p.device;
    let lba=if backup{device.blocks-1-ENTRY_BLOCKS}else{2};
    let old=if backup{&p.original.b}else{&p.original.a};
    let(header_lba,header)=if backup{
        (device.blocks-1,if restore{&p.original.backup}else{&p.backup})
    }else{(1,if restore{&p.original.primary}else{&p.primary})};
    for (i,(before,after)) in old.chunks_exact(BLOCK_SIZE).zip(p.entries.chunks_exact(BLOCK_SIZE)).enumerate(){
        if before==after{continue}
        let at=lba+i as u64;
        if !p.plan.permits_gpt_sector(at){return Err(Error::Verification)}
        write_exact(device,at,if restore{before}else{after})?;
    }
    if !p.plan.permits_gpt_sector(header_lba){return Err(Error::Verification)}
    write_exact(device,header_lba,header)?;
    barrier(device)?;
    Ok(())
}
fn commit_gpt(p:&Pending,readback:&mut Raw)->Result<(),Error>{
    let result=(||{write_copy(p,true,false)?;write_copy(p,false,false)?;
        readback.read(p.device)?;
        if !candidate_view(p).unchanged(&readback.view()){return Err(Error::Verification)}
        preserve::table(p.device,&readback.view()).map_err(|_|Error::Verification)?;
        Ok(())
    })();
    if result.is_ok(){return Ok(())}
    // Attempt both copies even if one restoration fails.
    let a=write_copy(p,true,true);let b=write_copy(p,false,true);
    if a.is_ok()&&b.is_ok()&&readback.read(p.device).is_ok()&&p.original.view().unchanged(&readback.view()){
        Err(Error::GptCommitRestored)
    }else{Err(Error::GptCommitUncertain)}
}

pub(crate) fn apply(device:BlockDeviceInfo,vfs:&mut VirtualFileSystem)->Result<bool,Error>{
    // Consume on every attempt; a retry must preview current media again.
    let current=owner();
    let p={
        let mut pending=PENDING.lock();
        if !pending.as_ref().is_some_and(|p|p.owner==current){return Err(Error::NoPending)}
        pending.take().ok_or(Error::NoPending)?
    };
    check_device(device)?;
    if !same_device(p.device,device){return Err(Error::Stale)}
    check_duplicate(device,p.plan.disk_guid)?;
    let mut readback=Raw::new()?;
    readback.read(device)?;
    if !p.original.view().unchanged(&readback.view()){return Err(Error::Stale)}
    let [esp,system]=p.plan.partitions;
    let payload=payload().ok_or(Error::Payload)?;
    let root_blocks=system.range.blocks().ok_or(Error::InvalidSelection)?;
    let esp_blocks=esp.range.blocks().ok_or(Error::InvalidSelection)?;
    if payload.len()/BLOCK_SIZE != esp_blocks as usize || payload.len()%BLOCK_SIZE!=0 ||
        !p.plan.permits_payload(esp.range.start,esp_blocks)||!p.plan.permits_payload(system.range.start,root_blocks){
        return Err(Error::Payload)
    }
    let protected=protected::load().map_err(Error::Whole)?;
    if let Some(data)=p.plan.data {
        let protected=protected.ok_or(Error::Payload)?;
        let size=data.range.blocks().ok_or(Error::InvalidSelection)?;
        if !p.plan.permits_payload(data.range.start,size){return Err(Error::Verification)}
        protected::write_and_verify(device,protected,to_spec(esp),to_spec(system),to_spec(data),||{
            readback.read(device).map_err(|_|InstallError::SnapshotFailed)?;
            if p.original.view().unchanged(&readback.view()){Ok(())}else{Err(InstallError::StalePreview)}
        }).map_err(Error::Whole)?;
        readback.read(device)?;
        if !p.original.view().unchanged(&readback.view()){return Err(Error::Stale)}
        commit_gpt(&p,&mut readback)?;
        crate::serial_write("[INSTALL-PROTECTED] both GPT copies committed; no live mount or grant\r\n");
        return Ok(true)
    }
    if protected.is_some(){return Err(Error::Payload)}
    // Allocate all buffers before the first destructive write.
    let mut fs=PreparedFormat::new(device,system.range.start,root_blocks).map_err(|_|Error::Fs)?;
    let mut scratch=buffer(payload.len().min(block::BLOCK_DMA_BUFFER_BYTES))?;
    readback.read(device)?;
    if !p.original.view().unchanged(&readback.view()){return Err(Error::Stale)}
    // Payload first: failure leaves the old GPT in place. Replacing a
    // selected extent is destructive even if GPT publication later fails.
    fs.write().map_err(|_|Error::Fs)?;
    write_exact(device,esp.range.start,payload)?;
    barrier(device)?;
    if fs.fsck().map_err(|_|Error::Verification)?.verdict!=dunitfs::FsckVerdict::Clean ||
        !verify_payload::matches_blocks(esp.range.start,BLOCK_SIZE,payload,&mut scratch,
            |lba,out|block::read_block(device.name,lba,out).ok()){
        return Err(Error::Verification)
    }
    crate::serial_write("[INSTALL-PRESERVE] full ESP and filesystem verified\r\n");
    readback.read(device)?;
    if !p.original.view().unchanged(&readback.view()){return Err(Error::Stale)}
    commit_gpt(&p,&mut readback)?;
    crate::serial_write("[INSTALL-PRESERVE] both GPT copies committed; PMBR unchanged\r\n");
    drop(fs);
    dunitfs::mount_global(vfs,"/persist",device,system.range.start,root_blocks).map_err(|_|Error::Mount)?;
    Ok(false)
}


struct WholePending { owner: Option<u64>, device: BlockDeviceInfo, front: Vec<u8>, back: Vec<u8>, back_lba: u64, protected: Option<protected::WholePlan> }
static WHOLE_PENDING:SpinLock<Option<WholePending>>=SpinLock::new(None);
#[derive(Clone,Copy)]
pub(crate) struct WholePreview { pub blocks:u64, pub root_start:u64, pub root_blocks:u64, pub data: Option<(u64,u64)> }
/// Separate destructive whole-disk preview, bound to the exact device and
/// original metadata sectors. GUI never uses the unpreviewed legacy command.
pub(crate) fn preview_whole(device:BlockDeviceInfo)->Result<WholePreview,Error>{
    cancel();
    check_device(device)?;
    let production=protected::load().map_err(Error::Whole)?;
    let (preview,protected)=if production.is_some(){
        let plan=protected::WholePlan::new(device).map_err(Error::Whole)?;
        let [_,system,data]=plan.partitions;
        (WholePreview{blocks:device.blocks,root_start:system.first_lba,root_blocks:system.last_lba-system.first_lba+1,
            data:Some((data.first_lba,data.last_lba-data.first_lba+1))},Some(plan))
    }else{
        let layout=super::plan(device).map_err(Error::Whole)?;
        (WholePreview{blocks:device.blocks,root_start:layout.root_start,root_blocks:layout.root_blocks,data:None},None)
    };
    let back_lba=device.blocks-33;
    let front=super::snapshot_region(device,0,34).map_err(Error::Whole)?;
    let back=super::snapshot_region(device,back_lba,33).map_err(Error::Whole)?;
    let current=owner();
    let other=PENDING.lock();
    let mut pending=WHOLE_PENDING.lock();
    if other.is_some()||pending.is_some(){return Err(Error::Busy)}
    *pending=Some(WholePending{owner:current,device,front,back,back_lba,protected});
    Ok(preview)
}
pub(crate) fn apply_whole(device:BlockDeviceInfo,vfs:&mut VirtualFileSystem)->Result<bool,Error>{
    let current=owner();
    let pending={
        let mut guard=WHOLE_PENDING.lock();
        if !guard.as_ref().is_some_and(|p|p.owner==current){return Err(Error::NoPending)}
        guard.take().ok_or(Error::NoPending)?
    };
    check_device(device)?;
    if !same_device(pending.device,device){return Err(Error::Stale)}
    let front=super::snapshot_region(device,0,34).map_err(Error::Whole)?;
    let back=super::snapshot_region(device,pending.back_lba,33).map_err(Error::Whole)?;
    if front!=pending.front||back!=pending.back{return Err(Error::Stale)}
    let production=protected::load().map_err(Error::Whole)?;
    if let Some(plan)=pending.protected {
        let payload=production.ok_or(Error::Payload)?;
        let [esp,system,data]=plan.partitions;
        let unchanged=||{
            let front=super::snapshot_region(device,0,34)?;
            let back=super::snapshot_region(device,pending.back_lba,33)?;
            if front==pending.front&&back==pending.back {Ok(())}else{Err(InstallError::StalePreview)}
        };
        protected::write_and_verify(device,payload,esp,system,data,unchanged).map_err(Error::Whole)?;
        unchanged().map_err(Error::Whole)?;
        let commit=(|| {
            gpt::write(device,plan.disk_guid,&plan.partitions).map_err(|_|Error::Gpt)?;
            barrier(device)?;
            gpt::verify_written_layout(device,plan.disk_guid,&plan.partitions,gpt::GPT_ENTRY_COUNT)
                .map_err(|_|Error::Verification)
        })();
        if commit.is_err(){
            let a=super::restore_region(device,0,&pending.front);
            let b=super::restore_region(device,pending.back_lba,&pending.back);
            return Err(if a&&b&&barrier(device).is_ok()&&unchanged().is_ok(){
                Error::GptCommitRestored
            }else{Error::GptCommitUncertain});
        }
        crate::serial_write("[INSTALL-PROTECTED] both GPT copies committed; no live mount or grant\r\n");
        return Ok(true)
    }
    if production.is_some(){return Err(Error::Payload)}
    super::install(device,vfs).map_err(Error::Whole)?;
    Ok(false)
}
