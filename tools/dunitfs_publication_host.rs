//! Functional v3 publication tests with independent stable-snapshot reloads.
//! The ordered host device models returned completion, not physical power loss.
use crate::drivers::block::{self, BlockDeviceInfo, BlockError, WriteBarrier, BLOCK_DMA_BUFFER_BYTES};
use crate::dunitfs::{self, DunitFs, DunitFsError, FsckVerdict};
use crate::dunitfs_recovery_device::{Event, Fault, Operation, RecoveryDevice};
use crate::dunitfs_v3_host::{crc32, empty, header, node, DATA, PART_START, SECTOR, SECTORS, SLOT_SECTORS};
use crate::vfs::{FileSystem, FileType, OpenFlags as F, VfsError as E};
use std::sync::Mutex;

const PRIMARY: u64 = PART_START as u64;
const MIRROR: u64 = PRIMARY + 1;
const SLOT0: u64 = PRIMARY + 2;
const SLOT1: u64 = SLOT0 + SLOT_SECTORS as u64;
const DATA0: u64 = PRIMARY + DATA as u64;
const DEVICE: BlockDeviceInfo = BlockDeviceInfo {
    name: "v3-checkpoint-test",
    driver: "host-checkpoint-model",
    block_size: SECTOR,
    blocks: (PART_START + SECTORS) as u64,
    readonly: false,
};
const SNAPSHOT: BlockDeviceInfo = BlockDeviceInfo {
    name: "v3-checkpoint-snapshot",
    ..DEVICE
};
static LIVE: Mutex<Option<RecoveryDevice>> = Mutex::new(None);
static CRASH: Mutex<Option<RecoveryDevice>> = Mutex::new(None);

fn read_live(lba: u64, out: &mut [u8]) -> Result<usize, BlockError> {
    LIVE.lock().unwrap().as_mut().unwrap().read(lba, out).map_err(|_| BlockError::Io)
}

fn write_live(lba: u64, contents: &[u8]) -> Result<usize, BlockError> {
    LIVE.lock().unwrap().as_mut().unwrap().write(lba, contents).map_err(|_| BlockError::Io)
}

fn barrier_live() -> Result<(), BlockError> {
    LIVE.lock().unwrap().as_mut().unwrap().barrier().map_err(|_| BlockError::Io)
}

fn read_snapshot(lba: u64, out: &mut [u8]) -> Result<usize, BlockError> {
    CRASH.lock().unwrap().as_mut().unwrap().read(lba, out).map_err(|_| BlockError::Io)
}

fn live<T>(op: impl FnOnce(&mut RecoveryDevice) -> T) -> T {
    op(LIVE.lock().unwrap().as_mut().unwrap())
}

fn install(bytes: Vec<u8>) {
    *LIVE.lock().unwrap() = Some(RecoveryDevice::from_durable(SECTOR, bytes).unwrap());
    block::register_device_with_write_barrier(DEVICE, read_live, write_live, WriteBarrier::Explicit(barrier_live));
}

fn initial_image() -> Vec<u8> {
    let mut slot = empty();
    node(&mut slot, 0, FileType::Directory, "tree", &[]);
    node(&mut slot, 1, FileType::File, "tree/kept", &[(DATA, 1)]);
    node(&mut slot, 2, FileType::File, "empty", &[]);
    let mut disk = vec![0; DEVICE.blocks as usize * SECTOR];
    let encoded = header(3, 0, 10, crc32(&slot));
    for lba in [PRIMARY, MIRROR] {
        let start = lba as usize * SECTOR;
        disk[start..start + SECTOR].copy_from_slice(&encoded);
    }
    let table = SLOT0 as usize * SECTOR;
    disk[table..table + slot.len()].copy_from_slice(&slot);
    let payload = DATA0 as usize * SECTOR;
    disk[payload..payload + SECTOR].fill(0xa6);
    disk
}

fn cut(operation: Operation, nth: usize, fault: Fault) {
    live(|dev| dev.inject(operation, nth, fault).unwrap());
}

fn load(device: BlockDeviceInfo) -> Result<DunitFs, DunitFsError> {
    DunitFs::load_installed_data(device, PRIMARY, SECTORS as u64)
}

fn headers(bytes: &[u8]) -> (&[u8], &[u8]) {
    let start = PRIMARY as usize * SECTOR;
    let (a, b) = bytes[start..start + 2 * SECTOR].split_at(SECTOR);
    (a, b)
}

fn metadata_state(raw: &[u8]) -> (u64, u32) {
    assert_eq!(crc32(&raw[..508]), u32::from_le_bytes(raw[508..].try_into().unwrap()));
    (u64::from_le_bytes(raw[24..32].try_into().unwrap()), u32::from_le_bytes(raw[32..36].try_into().unwrap()))
}

fn assert_snapshot(bytes: Vec<u8>, new: bool, split: bool) {
    let (primary, mirror) = headers(&bytes);
    assert_eq!(metadata_state(primary), if new { (11, 1) } else { (10, 0) });
    assert_eq!(metadata_state(mirror), if new && !split { (11, 1) } else { (10, 0) });
    *CRASH.lock().unwrap() = Some(RecoveryDevice::from_durable(SECTOR, bytes).unwrap());
    block::register_device_with_write_barrier(SNAPSHOT, read_snapshot, |_, _| {
        panic!("probe or read unexpectedly wrote a regressed stable snapshot")
    }, WriteBarrier::Explicit(|| panic!("probe or read unexpectedly issued a barrier")));
    let stats = dunitfs::fsck(SNAPSHOT, PRIMARY, SECTORS as u64).unwrap();
    assert!(stats.verdict == if split { FsckVerdict::Degraded } else { FsckVerdict::Clean });
    let mut fs = load(SNAPSHOT).unwrap();
    let actual = if new { "renamed/kept" } else { "tree/kept" };
    let other = if new { "tree/kept" } else { "renamed/kept" };
    assert_eq!(fs.stat(other), Err(E::NotFound));
    let opened = fs.open(actual, F::READ).unwrap();
    let mut bytes = [0; SECTOR];
    assert_eq!(fs.read(opened, &mut bytes), Ok(SECTOR));
    assert_eq!(bytes, [0xa6; SECTOR]);
    fs.close(opened).unwrap();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Slot,
    SlotBarrier,
    First,
    FirstBarrier,
    Mirror,
    MirrorBarrier,
}

fn commands(events: Vec<Event>) -> Vec<(Operation, Option<u64>)> {
    events.into_iter().filter_map(|event| {
        let op = event.operation?;
        (op != Operation::Read).then_some((op, event.lba))
    }).collect()
}

fn retry_commands(step: Step) -> Vec<(Operation, Option<u64>)> {
    const STEP_ORDER: [Step; 6] = [
        Step::Slot, Step::SlotBarrier, Step::First, Step::FirstBarrier, Step::Mirror, Step::MirrorBarrier,
    ];
    let mut expected = Vec::new();
    for step in STEP_ORDER.into_iter().skip_while(|&current| current != step) {
        match step {
            Step::Slot => expected.extend((0..SLOT_SECTORS)
                .step_by(BLOCK_DMA_BUFFER_BYTES / SECTOR)
                .map(|offset| (Operation::Write, Some(SLOT1 + offset as u64)))),
            Step::First => expected.push((Operation::Write, Some(PRIMARY))),
            Step::Mirror => expected.push((Operation::Write, Some(MIRROR))),
            Step::SlotBarrier | Step::FirstBarrier | Step::MirrorBarrier => {
                expected.push((Operation::Barrier, None));
            }
        }
    }
    expected
}

#[test]
fn each_failed_stage_preserves_exact_publication_and_retries_only_its_suffix() {
    let _kernel = crate::KERNEL.lock().unwrap();
    use Step::*;
    let batch_count = (SLOT_SECTORS * SECTOR).div_ceil(BLOCK_DMA_BUFFER_BYTES);
    for (step, operation, nth, fault, stable_new, split) in [
        (Slot, Operation::Write, 2, Fault::Short(SECTOR), false, false),
        (Slot, Operation::Write, 2, Fault::IoAfter(BLOCK_DMA_BUFFER_BYTES), false, false),
        (SlotBarrier, Operation::Barrier, 1, Fault::BarrierIo { persisted: false }, false, false),
        (SlotBarrier, Operation::Barrier, 1, Fault::BarrierIo { persisted: true }, false, false),
        (First, Operation::Write, batch_count + 1, Fault::Short(96), false, false),
        (First, Operation::Write, batch_count + 1, Fault::IoAfter(SECTOR), false, false),
        (FirstBarrier, Operation::Barrier, 2, Fault::BarrierIo { persisted: false }, false, false),
        (FirstBarrier, Operation::Barrier, 2, Fault::BarrierIo { persisted: true }, true, true),
        (Mirror, Operation::Write, batch_count + 2, Fault::Short(96), true, true),
        (Mirror, Operation::Write, batch_count + 2, Fault::IoAfter(SECTOR), true, true),
        (MirrorBarrier, Operation::Barrier, 3, Fault::BarrierIo { persisted: false }, true, true),
        (MirrorBarrier, Operation::Barrier, 3, Fault::BarrierIo { persisted: true }, true, false),
    ] {
        install(initial_image());
        let mut fs = load(DEVICE).unwrap();
        let retry = fs.open("empty", F::READ_WRITE).unwrap();
        cut(operation, nth, fault);
        assert_eq!(fs.rename("tree", "renamed"), Err(E::IoError), "{step:?} {fault:?}");
        assert_snapshot(live(|dev| dev.durable_bytes().to_vec()), stable_new, split);
        live(RecoveryDevice::take_trace);
        assert_eq!(fs.write(retry, b"cannot reuse anything"), Err(E::IoError));
        assert_eq!(fs.create("blocked"), Err(E::IoError));
        assert!(commands(live(RecoveryDevice::take_trace)).is_empty());
        fs.fsync(retry).unwrap();
        assert_eq!(commands(live(RecoveryDevice::take_trace)), retry_commands(step), "{step:?} {fault:?}");
        let bytes = live(|dev| dev.durable_bytes().to_vec());
        let (a, b) = headers(&bytes);
        assert_eq!(a, b, "the exact header, not a new generation");
        assert_snapshot(bytes, true, false);
        fs.close(retry).unwrap();
        assert!(commands(live(RecoveryDevice::take_trace)).is_empty());
    }
}

fn produce_split() -> Vec<u8> {
    install(initial_image());
    let mut fs = load(DEVICE).unwrap();
    cut(Operation::Barrier, 2, Fault::BarrierIo { persisted: true });
    assert_eq!(fs.rename("tree", "renamed"), Err(E::IoError));
    live(|dev| dev.durable_bytes().to_vec())
}

#[test]
fn split_reload_heals_before_mutating_and_only_explicit_sync_retries_on_error() {
    let _kernel = crate::KERNEL.lock().unwrap();
    let split = produce_split();
    install(split.clone());
    let mut reloaded = load(DEVICE).unwrap();
    assert!(dunitfs::fsck(DEVICE, PRIMARY, SECTORS as u64).unwrap().verdict == FsckVerdict::Degraded);
    let opened = reloaded.open("renamed/kept", F::READ).unwrap();
    assert_eq!(reloaded.ftruncate_handle(opened, 0), Err(E::PermissionDenied));
    reloaded.close(opened).unwrap();
    let awake = reloaded.open("empty", F::WRITE).unwrap();
    assert!(commands(live(RecoveryDevice::take_trace)).is_empty());

    // A caller-issued mutation may lazily heal the mirror, but it does not
    // change the staged namespace or data if that healing fails.
    cut(Operation::Write, 1, Fault::IoAfter(0));
    assert_eq!(reloaded.create("never-started"), Err(E::IoError));
    assert_eq!(reloaded.stat("never-started"), Err(E::NotFound));
    assert_eq!(commands(live(RecoveryDevice::take_trace)), vec![(Operation::Barrier, None), (Operation::Write, Some(MIRROR))]);
    assert_eq!(live(|dev| dev.durable_bytes().to_vec()), split);
    assert_eq!(reloaded.write(awake, &[1; SECTOR]), Err(E::IoError));
    assert!(commands(live(RecoveryDevice::take_trace)).is_empty());
    reloaded.fsync(awake).unwrap();
    assert_eq!(commands(live(RecoveryDevice::take_trace)), retry_commands(Step::Mirror));
    assert_snapshot(live(|dev| dev.durable_bytes().to_vec()), true, false);
    assert_eq!(reloaded.write(awake, &[1; SECTOR]), Ok(SECTOR));
    reloaded.fsync(awake).unwrap();
    let bytes = live(|dev| dev.durable_bytes().to_vec());
    let (a, b) = headers(&bytes);
    assert_eq!(a, b);
    assert_eq!(metadata_state(a), (12, 0));

    // The automatic transition on the first *successful* mutation similarly
    // seals the predecessor before making any change to the old slot.
    install(split);
    let mut reloaded = load(DEVICE).unwrap();
    live(RecoveryDevice::take_trace);
    assert_eq!(reloaded.create("first-new-mutation"), Ok(()));
    let trace = commands(live(RecoveryDevice::take_trace));
    assert_eq!(trace[..4], [
        (Operation::Barrier, None), (Operation::Write, Some(MIRROR)),
        (Operation::Barrier, None), (Operation::Write, Some(SLOT0)),
    ]);
}

#[test]
fn unknown_transport_is_fail_closed_only_for_writable_v3() {
    // The resize tests perform a real global DunitFS mount. Its boot-lifetime
    // cell cannot be cleared by the mutex that serializes the host fixtures.
    // Test the production formatter in a fresh process, never by bypassing
    // its mounted-filesystem refusal or relying on libtest's execution order.
    const TEST: &str = concat!(
        "dunitfs_publication_host::",
        stringify!(unknown_transport_is_fail_closed_only_for_writable_v3)
    );
    const FRESH_PROCESS: &str = "DUNIT_HOST_UNMOUNTED_PUBLICATION_CHILD";
    if std::env::var_os(FRESH_PROCESS).as_deref() != Some(std::ffi::OsStr::new(TEST)) {
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--test-threads", "1", "--format", "pretty", "--color", "never"])
            .env(FRESH_PROCESS, TEST)
            .output()
            .expect("start the unmounted DunitFS publication test in a fresh process");
        let stdout = String::from_utf8_lossy(&run.stdout);
        let passed = format!("test {TEST} ... ok");
        assert!(
            run.status.success() && stdout.lines().filter(|line| *line == passed).count() == 1,
            "fresh DunitFS publication test did not pass ({})\n{stdout}\n{}",
            run.status,
            String::from_utf8_lossy(&run.stderr),
        );
        return;
    }
    let _kernel = crate::KERNEL.lock().unwrap();
    install(initial_image());
    block::register_device(DEVICE, read_live, write_live);
    assert!(dunitfs::fsck(DEVICE, PRIMARY, SECTORS as u64).unwrap().verdict == FsckVerdict::Clean);
    assert_eq!(load(DEVICE).err(), Some(DunitFsError::UnsupportedOrdering));
    assert!(commands(live(RecoveryDevice::take_trace)).is_empty());
    // The legacy formatter and loader do not require a barrier declaration.
    dunitfs::format(DEVICE, PRIMARY, SECTORS as u64).unwrap();
    assert!(load(DEVICE).is_ok());
    assert!(commands(live(RecoveryDevice::take_trace)).iter().all(|(op, _)| *op == Operation::Write));
}

#[test]
fn payload_precedes_the_inactive_slot_and_is_not_rewritten_on_barrier_retry() {
    let _kernel = crate::KERNEL.lock().unwrap();
    install(initial_image());
    let mut fs = load(DEVICE).unwrap();
    let file = fs.open("empty", F::READ_WRITE).unwrap();
    live(RecoveryDevice::take_trace);
    assert_eq!(fs.write(file, &[9; SECTOR]), Ok(SECTOR));
    cut(Operation::Barrier, 1, Fault::BarrierIo { persisted: true });
    assert_eq!(fs.fsync(file), Err(E::IoError));
    let trace = commands(live(RecoveryDevice::take_trace));
    assert_eq!(trace[0], (Operation::Write, Some(DATA0 + 1)));
    assert_eq!(trace[1], (Operation::Write, Some(SLOT1)));
    assert_eq!(*trace.last().unwrap(), (Operation::Barrier, None));
    fs.fsync(file).unwrap();
    assert_eq!(commands(live(RecoveryDevice::take_trace)), retry_commands(Step::SlotBarrier));
    let durable = live(|dev| dev.durable_bytes().to_vec());
    let payload = (DATA0 as usize + 1) * SECTOR;
    assert_eq!(&durable[payload..payload + SECTOR], &[9; SECTOR]);
}
