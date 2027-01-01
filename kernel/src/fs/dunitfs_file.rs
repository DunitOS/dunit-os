//! Extent allocation and data updates under the mounted filesystem lock.
use super::bitmap::{bit_get, mark_free, mark_used};
use super::{
    alloc_run, clock, extent_run, fresh_cache_id, io, DunitFs, Result, VfsError, WriteAuthority, BLOCK_SIZE, MAX_EXTENTS,
};

impl DunitFs {
    pub(super) fn trim_extents(&mut self, index: usize, keep: u64) {
        let node = self.nodes[index].as_mut().expect("live filesystem node");
        let bitmap = &mut self.slot_image[..self.geom.bitmap_len()];
        let mut remaining = keep;
        let mut count = 0;
        for (start, len) in &mut node.extents[..node.extent_count] {
            let retained = (*len).min(remaining);
            let released = *len - retained;
            if released != 0 {
                let first = *start + retained;
                self.readahead.invalidate(first, released);
                mark_free(bitmap, first, released);
            }
            remaining -= retained;
            *len = retained;
            if retained == 0 {
                *start = 0;
            } else {
                count += 1;
            }
        }
        node.extent_count = count;
    }

    fn append_extents(&mut self, index: usize, mut remaining: u64) -> Result<()> {
        let exhausted = self.exhausted();
        let node = self.nodes[index].as_mut().expect("live filesystem node");
        let bitmap = &mut self.slot_image[..self.geom.bitmap_len()];
        while remaining != 0 {
            if node.extent_count == MAX_EXTENTS {
                let last = &mut node.extents[MAX_EXTENTS - 1];
                let start = last.0 + last.1;
                let end = start.checked_add(remaining).ok_or(exhausted)?;
                if end > self.geom.total_blocks || (start..end).any(|block| bit_get(bitmap, block))
                {
                    return Err(exhausted);
                }
                mark_used(bitmap, start, remaining);
                last.1 += remaining;
                return Ok(());
            }
            let (start, len) = alloc_run(bitmap, &self.geom, remaining).ok_or(exhausted)?;
            if let Some(last) = node.extents[..node.extent_count].last_mut() {
                if last.0 + last.1 == start {
                    last.1 += len;
                    mark_used(bitmap, start, len);
                    remaining -= len;
                    continue;
                }
            }
            node.extents[node.extent_count] = (start, len);
            node.extent_count += 1;
            mark_used(bitmap, start, len);
            remaining -= len;
        }
        Ok(())
    }

    /// Keep the allocation private under the backend lock until all data I/O
    /// succeeds. Roll back the suffix on allocation failure or short I/O.
    fn with_extent_growth(
        &mut self,
        index: usize,
        end: u64,
        write: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let needed = end.div_ceil(BLOCK_SIZE as u64);
        let owned = self.nodes[index]
            .as_ref()
            .ok_or(VfsError::NotFound)?
            .allocated_blocks();
        if needed <= owned {
            return write(self);
        }
        if needed > self.geom.total_blocks - self.geom.data_start {
            return Err(self.exhausted());
        }
        let result = self
            .append_extents(index, needed - owned)
            .and_then(|()| write(self));
        if result.is_err() {
            self.trim_extents(index, owned);
        }
        result
    }

    fn note_payload_write(&mut self) {
        if self.geom.version == super::Version::V3 {
            self.payload_needs_barrier = true;
        }
    }

    fn zero_extension(&mut self, index: usize, old_end: u64, new_end: u64) -> Result<()> {
        let node = self.nodes[index].as_ref().expect("live filesystem node");
        let (extents, count) = (node.extents, node.extent_count);
        let extents = &extents[..count];
        let block_size = BLOCK_SIZE as u64;
        let first = old_end / block_size;
        let within = (old_end % block_size) as usize;
        let mut logical = first;
        let end = new_end.div_ceil(block_size);
        while logical < end {
            let (physical, run) = extent_run(extents, logical).ok_or(VfsError::IoError)?;
            let blocks = run.min(end - logical);
            // Keep the old EOF prefix in the same transfer as the following
            // zeroed sectors when they belong to one contiguous extent.
            let mut sector;
            let first_sector = if logical == first && within != 0 {
                sector = [0u8; BLOCK_SIZE];
                self.read_data_block(physical, &mut sector)?;
                sector[within..].fill(0);
                Some(&sector)
            } else {
                None
            };
            self.readahead.invalidate(physical, blocks);
            self.note_payload_write();
            io::zero_partition_blocks(
                self.device,
                self.partition_start,
                self.geom.total_blocks,
                physical,
                blocks,
                first_sector,
            )
            .map_err(|_| VfsError::IoError)?;
            logical += blocks;
        }
        Ok(())
    }

    pub(super) fn resize_node(&mut self, index: usize, size: u64, authority: WriteAuthority) -> Result<()> {
        self.authorize_node_mutation(index, authority)?;
        let current = self.nodes[index].as_ref().ok_or(VfsError::NotFound)?.size;
        if size == current {
            return Ok(());
        }
        self.ensure_writable()?;
        if size < current {
            self.trim_extents(index, size.div_ceil(BLOCK_SIZE as u64));
        } else {
            self.with_extent_growth(index, size, |fs| fs.zero_extension(index, current, size))?;
        }
        self.invalidate_file_cache(index);
        self.set_written_size(index, size);
        self.commit()
    }

    pub(super) fn write_node(
        &mut self,
        index: usize,
        offset: usize,
        input: &[u8],
        authority: WriteAuthority,
    ) -> Result<usize> {
        self.authorize_node_mutation(index, authority)?;
        self.check_writable_access()?;
        if input.is_empty() {
            return Ok(0);
        }
        let end = offset.checked_add(input.len()).ok_or(VfsError::IoError)? as u64;
        let current = self.nodes[index].as_ref().ok_or(VfsError::NotFound)?.size;
        self.ensure_writable()?;
        self.with_extent_growth(index, end, |fs| {
            if offset as u64 > current {
                fs.zero_extension(index, current, offset as u64)?;
            }
            let result = fs.write_data(index, current, offset, input);
            // An existing sector may have changed even if the write failed.
            fs.invalidate_file_cache(index);
            result
        })?;
        self.set_written_size(index, current.max(end));
        Ok(input.len())
    }

    fn write_data(
        &mut self,
        index: usize,
        old_size: u64,
        offset: usize,
        input: &[u8],
    ) -> Result<()> {
        let node = self.nodes[index].as_ref().expect("live filesystem node");
        let (extents, extent_count) = (node.extents, node.extent_count);
        let mut done = 0;
        let mut sector = [0u8; BLOCK_SIZE];
        while done < input.len() {
            let position = offset + done;
            let logical = (position / BLOCK_SIZE) as u64;
            let within = position % BLOCK_SIZE;
            let remaining = input.len() - done;
            let (physical, run_blocks) =
                extent_run(&extents[..extent_count], logical).ok_or(VfsError::IoError)?;
            if within == 0 && remaining >= BLOCK_SIZE {
                let blocks = (remaining / BLOCK_SIZE)
                    .min(run_blocks as usize)
                    .min(io::MAX_IO_BATCH_BLOCKS);
                let bytes = blocks * BLOCK_SIZE;
                self.readahead.invalidate(physical, blocks as u64);
                self.note_payload_write();
                io::write_partition_blocks(
                    self.device,
                    self.partition_start,
                    self.geom.total_blocks,
                    physical,
                    &input[done..done + bytes],
                )
                .map_err(|_| VfsError::IoError)?;
                done += bytes;
                continue;
            }
            let count = remaining.min(BLOCK_SIZE - within);
            if (position - within) as u64 >= old_size {
                sector.fill(0);
            } else {
                self.read_data_block(physical, &mut sector)?;
            }
            sector[within..within + count].copy_from_slice(&input[done..done + count]);
            self.note_payload_write();
            self.write_raw(physical, &sector)?;
            done += count;
        }
        Ok(())
    }

    fn invalidate_file_cache(&mut self, index: usize) {
        self.nodes[index].as_mut().expect("live filesystem node").cache_id = fresh_cache_id();
    }

    fn set_written_size(&mut self, index: usize, size: u64) {
        let node = self.nodes[index].as_mut().expect("live filesystem node");
        node.size = size;
        node.mtime_ns = clock::monotonic_ns();
        self.dirty = true;
    }
}
