//! Architecture-neutral user virtual bounds, page admission and access checks.
//! Descriptor encodings, frame ownership bits, locking and TLB maintenance
//! stay in the architecture VMM. Callers explicitly choose the existing
//! lower bound (lookup, map or bootstrap device exclusion).

pub const PAGE_SIZE: usize = 4096;
pub const USER_END: usize = 0x0000_8000_0000_0000;

pub const fn page_aligned(address: usize) -> bool {
    address & (PAGE_SIZE - 1) == 0
}

#[derive(Clone, Copy)]
pub struct UserBounds {
    lower: usize,
}

impl UserBounds {
    /// The upper bound is the exclusive 47-bit Green Tea userspace ceiling.
    /// This does not itself authorize a mapping or grant any permissions.
    pub const fn new(lower: usize) -> Self {
        Self { lower }
    }

    pub const fn contains(self, address: usize) -> bool {
        address >= self.lower && address < USER_END
    }

    pub const fn contains_page(self, address: usize) -> bool {
        self.contains(address) && page_aligned(address)
    }

    /// Aligned half-open page range. Empty ranges at the upper bound are
    /// valid for traversal, not for admitting a new page.
    pub const fn page_range(self, start: usize, end: usize) -> bool {
        start >= self.lower
            && start <= end
            && end <= USER_END
            && page_aligned(start)
            && page_aligned(end)
    }

    /// A process-owned user mapping may not be global. Physical alignment
    /// checks only geometry: backing ownership remains with the VM owner.
    pub const fn admits_leaf(self, va: usize, phys: usize, global: bool) -> bool {
        self.contains_page(va) && page_aligned(phys) && !global
    }

    /// Byte span for per-page permission preflight. Existing syscall limits
    /// and empty-pointer exceptions are resolved by the caller before this
    /// helper; the span neither reads user memory nor pins an address space.
    pub fn span(self, start: usize, len: usize) -> Option<UserSpan> {
        let end = start.checked_add(len)?;
        (self.contains(start) && end <= USER_END).then_some(UserSpan { start, end })
    }
}

/// Checked, non-wrapping byte span within the chosen user bounds.
pub struct UserSpan {
    start: usize,
    end: usize,
}

impl UserSpan {
    pub fn pages(&self) -> impl Iterator<Item = usize> {
        let range = if self.start == self.end {
            self.start..self.start
        } else {
            (self.start & !(PAGE_SIZE - 1))..self.end
        };
        range.step_by(PAGE_SIZE)
    }
}

/// Common effective leaf permissions. A present user page is readable on
/// both current architectures. x86 may also represent a non-present mapping
/// (PROT_NONE), or borrowed backing; neither implies write/read authorization.
/// W^X admission remains in each caller/policy, not in this read-only view.
#[derive(Clone, Copy)]
pub struct LeafPermissions {
    pub present: bool,
    pub user: bool,
    pub writable: bool,
    pub executable: bool,
}

#[derive(Clone, Copy)]
pub enum UserOperation {
    Read,
    Write,
    Execute,
}

impl LeafPermissions {
    pub const fn allows(self, operation: UserOperation) -> bool {
        self.present
            && self.user
            && match operation {
                UserOperation::Read => true,
                UserOperation::Write => self.writable,
                UserOperation::Execute => self.executable,
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_existing_x86_page_and_range_acceptance() {
        let lookup = UserBounds::new(0);
        let mapping = UserBounds::new(PAGE_SIZE);
        let addresses = [
            0,
            1,
            PAGE_SIZE - 1,
            PAGE_SIZE,
            PAGE_SIZE + 1,
            USER_END - PAGE_SIZE,
            USER_END - 1,
            USER_END,
            USER_END + PAGE_SIZE,
            usize::MAX,
        ];
        for addr in addresses {
            assert_eq!(lookup.contains(addr), addr < USER_END);
            assert_eq!(
                mapping.contains_page(addr),
                addr != 0 && addr < USER_END && addr & (PAGE_SIZE - 1) == 0
            );
            for end in addresses {
                assert_eq!(
                    lookup.page_range(addr, end),
                    addr <= end && end <= USER_END && (addr | end) & (PAGE_SIZE - 1) == 0
                );
            }
            for phys in [0, 1, PAGE_SIZE, usize::MAX] {
                for global in [false, true] {
                    assert_eq!(
                        mapping.admits_leaf(addr, phys, global),
                        addr != 0
                            && addr < USER_END
                            && addr & (PAGE_SIZE - 1) == 0
                            && phys & (PAGE_SIZE - 1) == 0
                            && !global
                    );
                }
            }
        }
    }

    #[test]
    fn user_copy_spans_are_exact_and_never_wrap() {
        let b = UserBounds::new(0x20_0000);
        assert!(b.span(0x10_000, 1).is_none());
        assert!(b.span(USER_END, 0).is_none());
        assert!(b.span(USER_END - 1, 2).is_none());
        assert!(b.span(usize::MAX, 1).is_none());
        let addr = 0x20_0000;
        for (start, len, expected) in [
            (addr + 3, 0, &[][..]),
            (addr, 1, &[addr][..]),
            (addr + PAGE_SIZE - 1, 1, &[addr][..]),
            (addr + PAGE_SIZE - 1, 2, &[addr, addr + PAGE_SIZE][..]),
            (
                addr + 7,
                2 * PAGE_SIZE,
                &[addr, addr + PAGE_SIZE, addr + 2 * PAGE_SIZE][..],
            ),
            (USER_END - 1, 1, &[USER_END - PAGE_SIZE][..]),
        ] {
            assert!(b
                .span(start, len)
                .unwrap()
                .pages()
                .eq(expected.iter().copied()));
        }
    }

    #[test]
    fn complete_access_truth_table_preserves_x86_flag_semantics() {
        for bits in 0..16 {
            let p = LeafPermissions {
                present: bits & 1 != 0,
                user: bits & 2 != 0,
                writable: bits & 4 != 0,
                executable: bits & 8 != 0,
            };
            assert_eq!(p.allows(UserOperation::Read), bits & 3 == 3);
            assert_eq!(p.allows(UserOperation::Write), bits & 7 == 7);
            assert_eq!(p.allows(UserOperation::Execute), bits & 11 == 11);
        }
    }
}
