//! Memory-handle snapshot mapping; separate from shared-frame alias capability
//! policy. Initial data is copied into the owned backing rather than touching
//! the user virtual address in CPL0. Large zero tails stay lazy.
use super::*;
use crate::memory::vmm::AddressSpaceError;

impl Process {
    pub(super) fn map_memory_snapshot(
        &mut self, handle: Handle, requested: usize, len: usize,
    ) -> Result<usize, HandleError> {
        self.map_memory_snapshot_with(handle, requested, len,
            |space, page, flags| space.map_user_page(page, flags).map(|_| ()))
    }

    fn map_memory_snapshot_with(
        &mut self, handle: Handle, requested: usize, len: usize,
        mut materialize: impl FnMut(&mut AddressSpace, VirtualAddress, PageFlags) -> Result<(), AddressSpaceError>,
    ) -> Result<usize, HandleError> {
        let (copy_len, writable) = {
            let entry = self.handle_table.require(handle, RIGHT_MAP)?;
            match &entry.object {
                HandleObject::Memory(data) => (len.min(data.len()), entry.rights & RIGHT_WRITE != 0),
                _ => return Err(HandleError::WrongType),
            }
        };
        let requested_len = len.max(1);
        let page_len = requested_len.checked_add(USER_PAGE_SIZE - 1)
            .map(|n| n & !(USER_PAGE_SIZE - 1)).ok_or(HandleError::MapFailed)?;
        let previous_next = self.next_mmap_addr;
        // Final permissions are known before mapping; RO snapshots do not
        // temporarily expose writable user pages. Internal initialization
        // writes only our newly reserved, owned physical frames.
        let mapped = self.map_anonymous(requested, requested_len, writable, false, false, true)
            .map_err(|_| HandleError::MapFailed)?;
        let result = (|| {
            let entry = self.handle_table.get(handle)?;
            let HandleObject::Memory(data) = &entry.object else {
                return Err(HandleError::WrongType);
            };
            let mut space = self.address_space.as_ref().ok_or(HandleError::MapFailed)?.lock();
            let flags = PageFlags::NO_EXECUTE
                | if writable { PageFlags::WRITABLE } else { PageFlags::empty() };
            // Only the copied prefix needs backing. Existing eager pages are
            // already zero-filled; for a lazy reservation populate just these
            // pages, keeping all other pages as zero-filled-on-demand.
            for (index, chunk) in data[..copy_len].chunks(USER_PAGE_SIZE).enumerate() {
                let page = VirtualAddress(mapped + index * USER_PAGE_SIZE);
                if space.translate_user_page(page).map_err(|_| HandleError::MapFailed)?.is_none() {
                    materialize(&mut space, page, flags).map_err(|_| HandleError::MapFailed)?;
                }
                space.copy_owned_snapshot_page(page, chunk, writable)
                    .map_err(|_| HandleError::MapFailed)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            // Only our newly reserved anonymous pages can exist here, never
            // file-cache frames or shared aliases. Roll back without allocating
            // a new Vec or deferred-frame list on the allocation-failure path.
            let end = mapped + page_len;
            self.address_space.as_ref().ok_or(HandleError::MapFailed)?.lock()
                .unmap_mapped_in_range(mapped, end, None).map_err(|_| HandleError::MapFailed)?;
            if let Some(index) = self.lazy_vmas.iter().position(|vma| {
                vma.start == mapped && vma.end == end && matches!(vma.backing, lazy_vma::LazyBacking::Anon)
            }) {
                self.lazy_vmas.remove(index);
            }
            self.next_mmap_addr = previous_next;
            return Err(error);
        }
        Ok(mapped)
    }
}

#[cfg(feature = "boot-smoke-tests")]
pub(super) fn verify_snapshot_mapping(process: &mut Process) -> bool {
    fn check(process: &mut Process) -> Option<()> {
        let payload = [0x6du8; USER_PAGE_SIZE + 19];
        let h = process.handle_create_memory(payload.len()).ok()?;
        if process.handle_memory_write(h, &payload).ok()? != payload.len() { return None; }
        let ro = process.handle_dup(h, RIGHT_READ | RIGHT_MAP).ok()?;
        let request = lazy_vma::ANON_LAZY_THRESHOLD + USER_PAGE_SIZE;
        let cursor = process.next_mmap_addr;
        let lazy_count = process.lazy_vmas.len();
        let frames = process.address_space()?.user_frame_count();
        drop(process.take_retired_lazy());
        let pool = crate::memory::pmm::get_pmm()?;
        let free = pool.available_memory();

        // Use the real owning AddressSpace for the first page, then inject
        // the next allocation failure. No synthetic frame or mapping: check
        // actual PTEs, PMM reclamation, reservation metadata and cursor.
        let mut populated = 0;
        let result = process.map_memory_snapshot_with(h, 0, request,
            |space, page, flags| {
                if populated == 1 { return Err(AddressSpaceError::OutOfMemory); }
                space.map_user_page(page, flags)?;
                populated += 1;
                Ok(())
            });
        drop(process.take_retired_lazy());
        let (after_frames, unmapped) = {
            let space = process.address_space()?;
            (space.user_frame_count(), space.translate_user_page(VirtualAddress(cursor)).ok()?.is_none())
        };
        if result != Err(HandleError::MapFailed) || populated != 1
            || process.next_mmap_addr != cursor
            || process.lazy_vmas.len() != lazy_count
            || after_frames != frames || !unmapped || pool.available_memory() != free {
            return None;
        }

        // Production memory-handle mapper, with final read/write and read-only
        // rights. Check actual physical content, zero padding and unmapped
        // lazy tail without switching the active root or using raw user VAs.
        for (handle, writable) in [(h, true), (ro, false)] {
            let mapped = process.handle_map(handle, 0, request).ok()?;
            {
                let space = process.address_space()?;
                let (first, flags) = space.user_page_mapping(VirtualAddress(mapped)).ok()??;
                let (second, second_flags) = space.user_page_mapping(VirtualAddress(mapped + USER_PAGE_SIZE)).ok()??;
                for flags in [flags, second_flags] {
                    if !flags.contains(PageFlags::PRESENT | PageFlags::USER | PageFlags::NO_EXECUTE)
                        || flags.contains(PageFlags::WRITABLE) != writable { return None; }
                }
                let first = unsafe { core::slice::from_raw_parts(crate::memory::vmm::phys_to_virt(first.as_usize()) as *const u8, USER_PAGE_SIZE) };
                let second = unsafe { core::slice::from_raw_parts(crate::memory::vmm::phys_to_virt(second.as_usize()) as *const u8, USER_PAGE_SIZE) };
                if first != &payload[..USER_PAGE_SIZE] || second[..19] != payload[USER_PAGE_SIZE..]
                    || second[19..].iter().any(|&v| v != 0)
                    || space.translate_user_page(VirtualAddress(mapped + 2 * USER_PAGE_SIZE)).ok()?.is_some()
                    || space.user_frame_count() != frames + 2 { return None; }
            }
            process.unmap_range(mapped, request).ok()?;
            drop(process.take_retired_lazy());
            if process.address_space()?.user_frame_count() != frames || process.lazy_vmas.len() != lazy_count
                || pool.available_memory() != free { return None; }
        }
        Some(())
    }
    check(process).is_some()
}
