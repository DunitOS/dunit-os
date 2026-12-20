use crate::sync::SpinLock;

const PAGE_SIZE: usize = 4096;
pub const BLOCK_DMA_PAGES: usize = 16;
pub const BLOCK_DMA_BUFFER_BYTES: usize = PAGE_SIZE * BLOCK_DMA_PAGES;

/// Pre-allocated device-owned physical DMA frame paired with its HHDM virtual address.
#[derive(Clone, Copy)]
pub struct DmaPage {
    pub phys: u64,
    pub virt: usize,
}

impl DmaPage {
    pub const ZERO: Self = Self { phys: 0, virt: 0 };
}

/// Copies `length` bytes from `source` into pre-allocated DMA `pages`.
/// # Safety
/// Caller must ensure `source` is valid for reads of `length` bytes and
/// `pages.len() * PAGE_SIZE >= length`.
pub unsafe fn copy_to_dma_pages(pages: &[DmaPage], source: *const u8, length: usize) {
    let mut done = 0usize;
    for page in pages {
        if done >= length {
            break;
        }
        let bytes = (length - done).min(PAGE_SIZE);
        unsafe { core::ptr::copy_nonoverlapping(source.add(done), page.virt as *mut u8, bytes) };
        done += bytes;
    }
}

/// Copies `length` bytes from pre-allocated DMA `pages` into `target`.
/// # Safety
/// Caller must ensure `target` is valid for writes of `length` bytes and
/// `pages.len() * PAGE_SIZE >= length`.
pub unsafe fn copy_from_dma_pages(pages: &[DmaPage], target: *mut u8, length: usize) {
    let mut done = 0usize;
    for page in pages {
        if done >= length {
            break;
        }
        let bytes = (length - done).min(PAGE_SIZE);
        unsafe { core::ptr::copy_nonoverlapping(page.virt as *const u8, target.add(done), bytes) };
        done += bytes;
    }
}

pub(crate) const MAX_BLOCK_DEVICES: usize = 8;
pub const RAMBLK0_NAME: &str = "ramblk0";
const RAMBLK0_BLOCK_SIZE: usize = 512;
const RAMBLK0_BLOCKS: u64 = 8;
const RAMBLK0_BYTES: usize = RAMBLK0_BLOCK_SIZE * RAMBLK0_BLOCKS as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockError {
    NotFound,
    OutOfRange,
    BufferTooSmall,
    Io,
}

/// Ordering supported by a registered writable transport. This is not a
/// guarantee about the controller, backend cache, or physical media.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockDurability {
    Unknown,
    /// The driver already requests persistence before each write succeeds.
    OnWrite,
    /// The driver can request and await an explicit transport barrier.
    Explicit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BarrierError {
    Unsupported,
    ReadOnly,
    Device(BlockError),
}

#[derive(Clone, Copy)]
pub enum WriteBarrier {
    Unknown,
    OnWrite,
    Explicit(fn() -> Result<(), BlockError>),
}

#[derive(Clone, Copy)]
pub struct BlockDeviceInfo {
    pub name: &'static str,
    pub driver: &'static str,
    pub block_size: usize,
    pub blocks: u64,
    pub readonly: bool,
}

impl BlockDeviceInfo {
    pub const fn bytes(&self) -> u64 {
        self.block_size as u64 * self.blocks
    }
}

#[derive(Clone, Copy)]
struct BlockDeviceRegistration {
    info: BlockDeviceInfo,
    read_block: fn(u64, &mut [u8]) -> Result<usize, BlockError>,
    write_block: fn(u64, &[u8]) -> Result<usize, BlockError>,
    write_barrier: WriteBarrier,
}

struct BlockTable {
    devices: [Option<BlockDeviceRegistration>; MAX_BLOCK_DEVICES],
    count: usize,
}

static BLOCK_TABLE: SpinLock<BlockTable> = SpinLock::new(BlockTable {
    devices: [None; MAX_BLOCK_DEVICES],
    count: 0,
});

// Device callbacks run after the registry guard has been dropped.
static RAMBLK0_DATA: SpinLock<[u8; RAMBLK0_BYTES]> = SpinLock::new([0; RAMBLK0_BYTES]);

pub fn init() {
    seed_ramblk0();
    register(BlockDeviceRegistration {
        info: BlockDeviceInfo {
            name: RAMBLK0_NAME,
            driver: "ram-block",
            block_size: RAMBLK0_BLOCK_SIZE,
            blocks: RAMBLK0_BLOCKS,
            readonly: false,
        },
        read_block: ramblk0_read,
        write_block: ramblk0_write,
        write_barrier: WriteBarrier::Unknown,
    });
}

pub fn register_device(
    info: BlockDeviceInfo,
    read_block: fn(u64, &mut [u8]) -> Result<usize, BlockError>,
    write_block: fn(u64, &[u8]) -> Result<usize, BlockError>,
) {
    register_device_with_write_barrier(info, read_block, write_block, WriteBarrier::Unknown);
}

/// Register an ordering capability without changing the existing read/write
/// callbacks or implicitly issuing barriers for their callers.
pub fn register_device_with_write_barrier(
    info: BlockDeviceInfo,
    read_block: fn(u64, &mut [u8]) -> Result<usize, BlockError>,
    write_block: fn(u64, &[u8]) -> Result<usize, BlockError>,
    write_barrier: WriteBarrier,
) {
    register(BlockDeviceRegistration {
        info,
        read_block,
        write_block,
        write_barrier,
    });
}

pub fn snapshot(out: &mut [Option<BlockDeviceInfo>]) -> usize {
    let table = BLOCK_TABLE.lock();
    let count = table.count.min(out.len());
    for (target, device) in out[..count].iter_mut().zip(&table.devices[..count]) {
        *target = device.map(|device| device.info);
    }
    count
}

pub fn read_block(name: &str, lba: u64, buf: &mut [u8]) -> Result<usize, BlockError> {
    let Some(device) = find_device(name) else {
        return Err(BlockError::NotFound);
    };
    (device.read_block)(lba, buf)
}

pub fn write_block(name: &str, lba: u64, buf: &[u8]) -> Result<usize, BlockError> {
    let Some(device) = find_device(name) else {
        return Err(BlockError::NotFound);
    };
    if device.info.readonly {
        return Err(BlockError::Io);
    }
    (device.write_block)(lba, buf)
}

/// Query the capability; a read-only volume has no writable ordering contract.
pub fn durability(name: &str) -> Result<BlockDurability, BlockError> {
    let device = find_device(name).ok_or(BlockError::NotFound)?;
    Ok(match (device.info.readonly, device.write_barrier) {
        (true, _) | (_, WriteBarrier::Unknown) => BlockDurability::Unknown,
        (false, WriteBarrier::OnWrite) => BlockDurability::OnWrite,
        (false, WriteBarrier::Explicit(_)) => BlockDurability::Explicit,
    })
}

/// Order preceding *successful* writes on this transport. OnWrite needs no
/// extra command and does not probe liveness. Unknown is never success.
/// An explicit callback runs after the registration lock has been released.
pub fn write_barrier(name: &str) -> Result<(), BarrierError> {
    let device = find_device(name).ok_or(BarrierError::Device(BlockError::NotFound))?;
    if device.info.readonly {
        return Err(BarrierError::ReadOnly);
    }
    match device.write_barrier {
        WriteBarrier::Unknown => Err(BarrierError::Unsupported),
        WriteBarrier::OnWrite => Ok(()),
        WriteBarrier::Explicit(flush) => flush().map_err(BarrierError::Device),
    }
}

fn register(device: BlockDeviceRegistration) {
    let mut table = BLOCK_TABLE.lock();
    let existing = table.devices[..table.count].iter()
        .position(|entry| entry.is_some_and(|entry| entry.info.name == device.info.name));
    let index = existing.unwrap_or(table.count);
    if index == table.devices.len() { return; }
    table.devices[index] = Some(device);
    if existing.is_none() { table.count += 1; }
    drop(table);
    publish_device(device.info);
}

fn find_device(name: &str) -> Option<BlockDeviceRegistration> {
    let table = BLOCK_TABLE.lock();
    table.devices[..table.count].iter().flatten()
        .find(|device| device.info.name == name).copied()
}

fn publish_device(info: BlockDeviceInfo) {
    crate::drivers::registry::register(
        info.name,
        crate::drivers::registry::DeviceClass::Block,
        info.driver,
    );
}

fn seed_ramblk0() {
    let message = b"Dunit OS ramblk0 block device\n";
    let mut data = RAMBLK0_DATA.lock();
    for byte in data.iter_mut() {
        *byte = 0;
    }

    let mut msg_index = 0usize;
    while msg_index < message.len() && msg_index < data.len() {
        data[msg_index] = message[msg_index];
        msg_index += 1;
    }
}

fn ramblk0_read(lba: u64, buf: &mut [u8]) -> Result<usize, BlockError> {
    if lba >= RAMBLK0_BLOCKS {
        return Err(BlockError::OutOfRange);
    }
    if buf.len() < RAMBLK0_BLOCK_SIZE {
        return Err(BlockError::BufferTooSmall);
    }

    let offset = lba as usize * RAMBLK0_BLOCK_SIZE;
    let data = RAMBLK0_DATA.lock();
    buf[..RAMBLK0_BLOCK_SIZE].copy_from_slice(&data[offset..offset + RAMBLK0_BLOCK_SIZE]);
    Ok(RAMBLK0_BLOCK_SIZE)
}

fn ramblk0_write(lba: u64, buf: &[u8]) -> Result<usize, BlockError> {
    if lba >= RAMBLK0_BLOCKS {
        return Err(BlockError::OutOfRange);
    }
    if buf.len() < RAMBLK0_BLOCK_SIZE {
        return Err(BlockError::BufferTooSmall);
    }

    let offset = lba as usize * RAMBLK0_BLOCK_SIZE;
    let mut data = RAMBLK0_DATA.lock();
    data[offset..offset + RAMBLK0_BLOCK_SIZE].copy_from_slice(&buf[..RAMBLK0_BLOCK_SIZE]);
    Ok(RAMBLK0_BLOCK_SIZE)
}
