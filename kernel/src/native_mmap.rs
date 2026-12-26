//! Shared native mmap argument boundary. A checked request is not a mapping,
//! a task identity, or permission to replace any existing region.
use crate::native_call::numbers::EINVAL;

const MAP_SHARED: u32 = 1;
const MAP_PRIVATE: u32 = 2;
const MAP_FIXED: u32 = 16;
const MAP_ANONYMOUS: u32 = 32;
const MAP_GUARD: u32 = 64;
#[cfg(any(target_arch = "x86_64", test))]
const PROT_WRITE: u32 = 2;
#[cfg(any(target_arch = "x86_64", test))]
const PROT_EXEC: u32 = 4;
const PAGE_MASK: usize = 4095;

#[cfg(any(target_arch = "x86_64", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AnonymousMmap {
    pub(crate) address: usize,
    pub(crate) length: usize,
    pub(crate) writable: bool,
    pub(crate) executable: bool,
    pub(crate) guarded: bool,
    pub(crate) accessible: bool,
    pub(crate) fixed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MmapRequest {
    address: usize,
    length: usize,
    prot: u32,
    flags: u32,
}

impl MmapRequest {
    /// Preserve the original native x86 check and error ordering exactly.
    /// Owner-specific range conflicts, backing and OOM are handled after it.
    pub(crate) fn validate(address: usize, length: usize, prot: u32, flags: u32) -> Result<Self, i64> {
        let share_bits = flags & (MAP_SHARED | MAP_PRIVATE);
        if length == 0 || prot & !7 != 0 || prot & 6 == 6
            || flags & !(MAP_SHARED | MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS | MAP_GUARD) != 0
            || share_bits.count_ones() != 1
            || (flags & MAP_FIXED != 0 && (address == 0 || flags & MAP_GUARD != 0))
            || (flags & MAP_SHARED != 0 && (flags & (MAP_ANONYMOUS | MAP_GUARD)) != 0)
            || address & PAGE_MASK != 0
        {
            return Err(EINVAL);
        }
        Ok(Self { address, length, prot, flags })
    }

    #[cfg(any(target_arch = "x86_64", test))]
    pub(crate) fn anonymous(self) -> Option<AnonymousMmap> {
        (self.flags & MAP_ANONYMOUS != 0).then_some(AnonymousMmap {
            address: self.address,
            length: self.length,
            writable: self.prot & PROT_WRITE != 0,
            executable: self.prot & PROT_EXEC != 0,
            guarded: self.flags & MAP_GUARD != 0,
            accessible: self.prot != 0,
            fixed: self.flags & MAP_FIXED != 0,
        })
    }

    /// The private ARM allocator qualification admits only the exact
    /// libdunit anonymous RW, automatic-address subset. A checked request
    /// outside this scope is not silently translated into a different map.
    #[cfg(any(target_arch = "aarch64", test))]
    pub(crate) fn private_heap_length(self) -> Result<usize, i64> {
        use crate::native_call::numbers::EOPNOTSUPP;
        if self.address != 0 || self.prot != 3 || self.flags != (MAP_PRIVATE | MAP_ANONYMOUS) {
            return Err(EOPNOTSUPP);
        }
        self.length.checked_add(PAGE_MASK).map(|len| len & !PAGE_MASK).ok_or(EINVAL)
    }
}
