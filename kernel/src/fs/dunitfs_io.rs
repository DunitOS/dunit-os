//! Coalesced multi-block I/O and bounded read-ahead for DunitFS.

use alloc::vec::Vec;

use super::{DunitFsError, BLOCK_SIZE};
use crate::drivers::block::{self, BlockDeviceInfo, BLOCK_DMA_BUFFER_BYTES};

pub(super) const MAX_IO_BATCH_BLOCKS: usize = BLOCK_DMA_BUFFER_BYTES / BLOCK_SIZE;
const READAHEAD_BLOCKS: u64 = u64::BITS as u64;

fn prefix_mask(blocks: u64) -> u64 {
    u64::MAX.checked_shr((READAHEAD_BLOCKS - blocks) as u32).unwrap_or(0)
}

/// Two lazily allocated 32 KiB windows per mounted filesystem, most recent first.
pub(super) struct ReadAheadCache {
    windows: [ReadAheadWindow; 2],
}

struct ReadAheadWindow {
    start_block: u64,
    loaded_blocks: u64,
    valid: u64, // Bit i marks sector start_block + i as safe to serve.
    buf: Vec<u8>,
}

impl ReadAheadCache {
    pub(super) const fn new() -> Self {
        Self { windows: [const { ReadAheadWindow::new() }; 2] }
    }

    pub(super) fn invalidate(&mut self, start: u64, blocks: u64) {
        if blocks == 0 {
            return;
        }
        let end = start.saturating_add(blocks);
        for window in &mut self.windows {
            window.invalidate(start, end);
        }
        if self.windows[0].valid == 0 && self.windows[1].valid != 0 {
            self.windows.swap(0, 1);
        }
    }

    /// Reads bytes at `(physical_block, within)` for a file extent run of
    /// `run_blocks` contiguous blocks starting at `physical_block`.
    pub(super) fn read_from_run(
        &mut self,
        device: BlockDeviceInfo,
        part_start: u64,
        part_blocks: u64,
        physical_block: u64,
        run_blocks: u64,
        within: usize,
        dst: &mut [u8],
    ) -> core::result::Result<usize, DunitFsError> {
        let max_run_bytes = (run_blocks as usize).saturating_mul(BLOCK_SIZE).saturating_sub(within);
        let want = dst.len().min(max_run_bytes);
        if want == 0 {
            return Ok(0);
        }

        for index in 0..self.windows.len() {
            if let Some(hit) = self.windows[index].copy_hit(physical_block, within, &mut dst[..want]) {
                self.windows.swap(0, index);
                return Ok(hit);
            }
        }

        // Large aligned transfers bypass the read-ahead copy and DMA directly into `dst`.
        if within == 0 && want >= BLOCK_SIZE * 2 && run_blocks >= 2 {
            let full_blocks = (want / BLOCK_SIZE).min(run_blocks as usize).min(MAX_IO_BATCH_BLOCKS);
            if full_blocks >= 2 {
                let bytes = full_blocks * BLOCK_SIZE;
                read_partition_blocks(
                    device,
                    part_start,
                    part_blocks,
                    physical_block,
                    &mut dst[..bytes],
                )?;
                return Ok(bytes);
            }
        }

        // Repair only the missing run in a warm window, bounded by the
        // current extent. A short read never publishes the affected bytes.
        for (index, window) in self.windows.iter_mut().enumerate() {
            if let Some(block) = window.block_index(physical_block) {
                let missing = ((!window.valid >> block).trailing_ones() as u64)
                    .min(window.loaded_blocks - block as u64)
                    .min(run_blocks);
                let begin = block * BLOCK_SIZE;
                let end = begin + missing as usize * BLOCK_SIZE;
                read_partition_blocks(
                    device, part_start, part_blocks, physical_block, &mut window.buf[begin..end],
                )?;
                window.valid |= prefix_mask(missing) << block;
                let copied = window.copy_hit(physical_block, within, &mut dst[..want]).unwrap_or(0);
                self.windows.swap(0, index);
                return Ok(copied);
            }
        }

        // Fill the least recently used window, retaining the other stream.
        let index = usize::from(self.windows[0].valid != 0);
        let window = &mut self.windows[index];
        let fetch_blocks = run_blocks.min(READAHEAD_BLOCKS).max(1);
        let fetch_bytes = fetch_blocks as usize * BLOCK_SIZE;
        if window.buf.len() < fetch_bytes {
            if window.buf.try_reserve_exact(fetch_bytes - window.buf.len()).is_err() {
                // Fall back to uncached single-block read on tight kernel heap.
                let mut single = [0u8; BLOCK_SIZE];
                read_partition_blocks(device, part_start, part_blocks, physical_block, &mut single)?;
                let count = want.min(BLOCK_SIZE - within);
                dst[..count].copy_from_slice(&single[within..within + count]);
                return Ok(count);
            }
            window.buf.resize(fetch_bytes, 0);
        }
        window.loaded_blocks = 0;
        window.valid = 0;
        read_partition_blocks(
            device,
            part_start,
            part_blocks,
            physical_block,
            &mut window.buf[..fetch_bytes],
        )?;
        window.start_block = physical_block;
        window.loaded_blocks = fetch_blocks;
        window.valid = prefix_mask(fetch_blocks);
        let copied = window.copy_hit(physical_block, within, &mut dst[..want]).unwrap_or(0);
        self.windows.swap(0, index);
        Ok(copied)
    }
}

impl ReadAheadWindow {
    const fn new() -> Self {
        Self { start_block: 0, loaded_blocks: 0, valid: 0, buf: Vec::new() }
    }

    fn block_index(&self, physical_block: u64) -> Option<usize> {
        let block = physical_block.checked_sub(self.start_block)?;
        (block < self.loaded_blocks).then_some(block as usize)
    }

    fn invalidate(&mut self, start: u64, end: u64) {
        let first = start.saturating_sub(self.start_block);
        if first >= self.loaded_blocks || end <= self.start_block {
            return;
        }
        let last = end.saturating_sub(self.start_block).min(self.loaded_blocks);
        self.valid &= !(prefix_mask(last) & !prefix_mask(first));
        if self.valid == 0 {
            self.loaded_blocks = 0;
        }
    }

    fn copy_hit(&self, physical_block: u64, within: usize, dst: &mut [u8]) -> Option<usize> {
        let start = self.block_index(physical_block)?;
        let valid_blocks = (self.valid >> start).trailing_ones() as usize;
        let buf_off = start * BLOCK_SIZE + within;
        let avail = (valid_blocks * BLOCK_SIZE).saturating_sub(within);
        let count = dst.len().min(avail);
        if count == 0 {
            return None;
        }
        dst[..count].copy_from_slice(&self.buf[buf_off..buf_off + count]);
        Some(count)
    }
}

/// Reads contiguous `BLOCK_SIZE`-aligned bytes starting at `relative`, coalesced into DMA batches.
pub(super) fn read_partition_blocks(
    device: BlockDeviceInfo,
    start: u64,
    blocks: u64,
    relative: u64,
    data: &mut [u8],
) -> core::result::Result<(), DunitFsError> {
    if data.is_empty() || data.len() % BLOCK_SIZE != 0 {
        return Err(DunitFsError::Io);
    }
    let count = (data.len() / BLOCK_SIZE) as u64;
    if relative.checked_add(count).map(|end| end > blocks).unwrap_or(true) {
        return Err(DunitFsError::Io);
    }
    let max_bytes = MAX_IO_BATCH_BLOCKS * BLOCK_SIZE;
    let mut done = 0usize;
    while done < data.len() {
        let chunk = (data.len() - done).min(max_bytes);
        let lba = start + relative + (done / BLOCK_SIZE) as u64;
        let read = block::read_block(device.name, lba, &mut data[done..done + chunk])
            .map_err(|_| DunitFsError::Io)?;
        if read != chunk {
            return Err(DunitFsError::Io);
        }
        done += chunk;
    }
    Ok(())
}

/// Writes contiguous `BLOCK_SIZE`-aligned bytes starting at `relative`, coalesced into DMA batches.
pub(super) fn write_partition_blocks(
    device: BlockDeviceInfo,
    start: u64,
    blocks: u64,
    relative: u64,
    data: &[u8],
) -> core::result::Result<(), DunitFsError> {
    if data.is_empty() || data.len() % BLOCK_SIZE != 0 {
        return Err(DunitFsError::Io);
    }
    let count = (data.len() / BLOCK_SIZE) as u64;
    if relative.checked_add(count).map(|end| end > blocks).unwrap_or(true) {
        return Err(DunitFsError::Io);
    }
    let max_bytes = MAX_IO_BATCH_BLOCKS * BLOCK_SIZE;
    let mut done = 0usize;
    while done < data.len() {
        let chunk = (data.len() - done).min(max_bytes);
        let lba = start + relative + (done / BLOCK_SIZE) as u64;
        let written = block::write_block(device.name, lba, &data[done..done + chunk])
            .map_err(|_| DunitFsError::Io)?;
        if written != chunk {
            return Err(DunitFsError::Io);
        }
        done += chunk;
    }
    Ok(())
}

/// Zeroes a contiguous range, optionally writing a preserved first sector.
pub(super) fn zero_partition_blocks(
    device: BlockDeviceInfo,
    start: u64,
    blocks: u64,
    relative: u64,
    count: u64,
    first_sector: Option<&[u8; BLOCK_SIZE]>,
) -> core::result::Result<(), DunitFsError> {
    if count == 0 {
        return Ok(());
    }
    if let Some(sector) = first_sector.filter(|_| count == 1) {
        return write_partition_blocks(device, start, blocks, relative, sector);
    }
    let batch_bytes = count.min(MAX_IO_BATCH_BLOCKS as u64) as usize * BLOCK_SIZE;
    let mut batch = Vec::new();
    batch.try_reserve_exact(batch_bytes).map_err(|_| DunitFsError::Io)?;
    batch.resize(batch_bytes, 0u8);
    if let Some(sector) = first_sector {
        batch[..BLOCK_SIZE].copy_from_slice(sector);
    }
    let mut done_blocks = 0u64;
    while done_blocks < count {
        let chunk_blocks = (count - done_blocks).min(MAX_IO_BATCH_BLOCKS as u64);
        let chunk_bytes = chunk_blocks as usize * BLOCK_SIZE;
        write_partition_blocks(
            device,
            start,
            blocks,
            relative + done_blocks,
            &batch[..chunk_bytes],
        )?;
        if done_blocks == 0 && first_sector.is_some() {
            batch[..BLOCK_SIZE].fill(0);
        }
        done_blocks += chunk_blocks;
    }
    Ok(())
}
