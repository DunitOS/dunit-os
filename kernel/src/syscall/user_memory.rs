//! User mapping ownership spans validation and every byte/pixel access.
use super::*;

/// Verify every page spanned by `[ptr, ptr+size)` is present, user-accessible
/// and (optionally) writable. Unlike [`validate_user_mapping`] this does NOT
/// impose the small [`MAX_USER_COPY`] cap, so it suits large bulk transfers
/// (e.g. `fb_present`) whose own upper bound is enforced by the caller. The
/// address range and mapping are checked together by the pinned view.
pub(super) fn validate_user_pages(ptr: u64, size: usize, writable: bool) -> Result<(), i64> {
    with_mapping(ptr, size, writable, |_| Ok(()))
}

pub fn user_copy_is_range_checked_only() -> bool {
    false
}

pub(crate) fn copy_string_from_user_len(
    ptr: *const u8,
    len: usize,
    max_len: usize,
) -> Result<String, i64> {
    if max_len == 0 || max_len > MAX_USER_COPY {
        syscall_log!("[SYSCALL] invalid user string max_len={}\r\n", max_len);
        return Err(EINVAL);
    }

    if len > max_len {
        syscall_log!(
            "[SYSCALL] user string too large: len={}, max={}\r\n",
            len,
            max_len
        );
        return Err(ENAMETOOLONG);
    }

    // Parsing occurs after every byte has been copied and all mapping guards
    // have ended. No heap allocation, UTF-8 work or owned-output retirement
    // nests inside an address-space guard.
    let bytes = copy_buffer_from_user(ptr, len)?;
    if bytes.contains(&0) {
        return Err(EINVAL);
    }
    String::from_utf8(bytes).map_err(|_| EINVAL)
}

/// Each mapping scope validates and reads at most one page. Reacquire the
/// active address-space owner for every chunk: an unmap or permission change
/// between chunks must fail validation before another user byte is accessed.
/// Only a complete owned copy is returned; this is not an atomic snapshot of
/// userspace contents across chunks.
pub(crate) fn copy_buffer_from_user(ptr: *const u8, len: usize) -> Result<Vec<u8>, i64> {
    if len == 0 {
        return Ok(Vec::new());
    }

    validate_user_range(ptr as u64, len)?;
    // Allocate and initialize before pinning a mapping. The callback only
    // overwrites initialized kernel bytes and cannot grow or drop this Vec.
    let mut out = Vec::new();
    if out.try_reserve_exact(len).is_err() {
        return Err(crate::syscall::ENOMEM);
    }
    out.resize(len, 0);
    let mut offset = 0;
    while offset < len {
        let address = ptr as u64 + offset as u64;
        let count = (4096 - (address as usize & 4095)).min(len - offset);
        with_mapping(address, count, false, |mapping| {
            mapping.copy_into(&mut out[offset..offset + count]);
            Ok(())
        })?;
        offset += count;
    }
    Ok(out)
}

pub(crate) fn copy_buffer_to_user(ptr: *mut u8, data: &[u8]) -> Result<(), i64> {
    if data.is_empty() {
        return Ok(());
    }

    validate_user_range(ptr as u64, data.len())?;
    with_mapping(ptr as u64, data.len(), true, |mapping| {
        mapping.copy_from(data);
        Ok(())
    })
}

use crate::memory::vmm::{AddressSpace, PageFlags, VirtualAddress};
use crate::user_vm::{LeafPermissions, UserBounds, UserOperation};
use core::marker::PhantomData;
#[derive(Clone, Copy)]
enum Backing<'a> {
    User(&'a AddressSpace),
    #[cfg(feature = "boot-smoke-tests")]
    Bootstrap {
        _irq: &'a crate::sync::InterruptGuard,
    },
    Empty,
}
/// A CPU-bound raw view whose mapping owner stays locked through the callback.
/// Only owned bytes/scalars leave it; no user slice or AS guard is exported.
pub(super) struct UserMapping<'a> {
    ptr: u64,
    len: usize,
    writable: bool,
    backing: Backing<'a>,
    _cpu_bound: PhantomData<*mut ()>,
}
fn leaf_permissions(flags: PageFlags) -> LeafPermissions {
    LeafPermissions {
        present: flags.contains(PageFlags::PRESENT),
        user: flags.contains(PageFlags::USER),
        writable: flags.contains(PageFlags::WRITABLE),
        executable: !flags.contains(PageFlags::NO_EXECUTE),
    }
}
impl UserMapping<'_> {
    fn flags(&self, page: u64) -> Result<PageFlags, i64> {
        let address = VirtualAddress::from_usize(page as usize);
        match &self.backing {
            Backing::User(space) => space.user_page_flags(address),
            #[cfg(feature = "boot-smoke-tests")]
            Backing::Bootstrap { .. } => crate::memory::vmm::active_user_page_flags(address),
            Backing::Empty => return Err(EFAULT),
        }
        .map_err(|_| EFAULT)?
        .ok_or(EFAULT)
    }
    fn validate(&self) -> Result<(), i64> {
        if self.len == 0 {
            return Ok(());
        }
        // The syscall's pre-existing pointer/length checks ran before this
        // pin. Keep those policies and the empty-buffer exception unchanged.
        let span = UserBounds::new(0)
            .span(usize::try_from(self.ptr).map_err(|_| EFAULT)?, self.len)
            .ok_or(EFAULT)?;
        let operation = if self.writable { UserOperation::Write } else { UserOperation::Read };
        for page in span.pages() {
            let p = leaf_permissions(self.flags(page as u64)?);
            if !p.allows(operation) { return Err(EFAULT); }
        }
        Ok(())
    }
    pub(super) fn executable(&self) -> bool {
        self.len != 0
            && self
                .flags(self.ptr & !4095)
                .map(|flags| leaf_permissions(flags).allows(UserOperation::Execute))
                .unwrap_or(false)
    }
    pub(super) fn copy_into(&self, out: &mut [u8]) {
        assert_eq!(out.len(), self.len);
        if self.len != 0 {
            // The caller owns the kernel buffer; the guard pins ordinary user RAM.
            unsafe { core::ptr::copy_nonoverlapping(self.ptr as *const u8, out.as_mut_ptr(), self.len) }
        }
    }
    pub(super) fn copy_from(&self, data: &[u8]) {
        assert!(self.writable && data.len() == self.len);
        if self.len != 0 {
            unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), self.ptr as *mut u8, self.len) }
        }
    }
    pub(super) fn write_byte(&self, offset: usize, value: u8) {
        assert!(self.writable && offset < self.len);
        unsafe {
            core::ptr::write_volatile((self.ptr as *mut u8).add(offset), value);
        }
    }
    /// Destination must be a valid kernel-owned span of `count` u32 words.
    /// Validate the source once per row, preserving forward volatile blit
    /// semantics without adding a bounds check to every framebuffer pixel.
    pub(super) unsafe fn copy_words_volatile(
        &self,
        offset: usize,
        destination: *mut u32,
        count: usize,
    ) {
        assert!(count
            .checked_mul(4)
            .and_then(|bytes| offset.checked_add(bytes))
            .is_some_and(|end| end <= self.len));
        let source = (self.ptr as usize + offset) as *const u8;
        if source as usize & 3 == 0 {
            core::ptr::copy_nonoverlapping(source as *const u32, destination, count);
        } else {
            core::ptr::copy_nonoverlapping(source, destination as *mut u8, count * 4);
        }
    }
}
pub(super) fn with_mapping<R>(
    ptr: u64,
    len: usize,
    writable: bool,
    op: impl for<'a> FnOnce(UserMapping<'a>) -> Result<R, i64>,
) -> Result<R, i64> {
    with_mappings([(ptr, len, writable)], |[mapping]| op(mapping))
}

fn validated_mappings<'a, const N: usize>(
    ranges: [(u64, usize, bool); N],
    backing: Backing<'a>,
) -> Result<[UserMapping<'a>; N], i64> {
    let mappings = ranges.map(|(ptr, len, writable)| UserMapping {
        ptr,
        len,
        writable,
        backing,
        _cpu_bound: PhantomData,
    });
    for mapping in &mappings {
        mapping.validate()?;
    }
    Ok(mappings)
}

/// Revalidate already prefaulted ranges without reentering task lookup.
pub(super) fn with_resident_mappings<R, const N: usize>(
    ranges: [(u64, usize, bool); N],
    op: impl for<'a> FnOnce([UserMapping<'a>; N]) -> Result<R, i64>,
) -> Result<R, i64> {
    validate_ranges(ranges)?;
    let space = crate::process::active_address_space_pin().ok_or(EFAULT)?;
    let guard = space.lock();
    op(validated_mappings(ranges, Backing::User(&guard))?)
}

fn validate_ranges<const N: usize>(ranges: [(u64, usize, bool); N]) -> Result<(), i64> {
    if ranges.iter().any(|&(ptr, len, _)| len != 0 && !is_valid_user_pointer(ptr, len)) {
        return Err(EFAULT);
    }
    Ok(())
}

/// Pin and preflight every range before the callback writes any of them.
/// The callback may only acquire locks ordered after the mapping lock.
pub(super) fn with_mappings<R, const N: usize>(
    ranges: [(u64, usize, bool); N],
    op: impl for<'a> FnOnce([UserMapping<'a>; N]) -> Result<R, i64>,
) -> Result<R, i64> {
    if ranges.iter().all(|&(_, len, _)| len == 0) {
        return op(validated_mappings(ranges, Backing::Empty)?);
    }
    validate_ranges(ranges)?;
    if let Some(space) = crate::process::active_address_space_pin() {
        let guard = space.lock();
        if let Ok(mappings) = validated_mappings(ranges, Backing::User(&guard)) {
            return op(mappings);
        }
        drop(guard);
        for (ptr, len, writable) in ranges {
            if len != 0 && !crate::process::ensure_current_lazy_pages(ptr, len, writable) {
                return Err(EFAULT);
            }
        }
        let guard = space.lock();
        op(validated_mappings(ranges, Backing::User(&guard))?)
    } else {
        // Only the early ring-3 bootstrap tests use user pages in the permanent
        // kernel root without a dispatched Process. No production fallback.
        #[cfg(feature = "boot-smoke-tests")]
        {
            let irq = crate::sync::InterruptGuard::new();
            op(validated_mappings(ranges, Backing::Bootstrap { _irq: &irq })?)
        }
        #[cfg(not(feature = "boot-smoke-tests"))]
        {
            Err(EFAULT)
        }
    }
}
