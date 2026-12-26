//! Architecture-neutral user virtual bounds, page admission and access checks.
//! Descriptor encodings, frame ownership bits, locking and TLB maintenance
//! stay in the architecture VMM. Callers explicitly choose the existing
//! lower bound (lookup, map or bootstrap device exclusion).

pub const PAGE_SIZE: usize = 4096;
pub const USER_END: usize = 0x0000_8000_0000_0000;
// Native automatic mmap address floor, not a mapping authorization.
pub const USER_MMAP_BASE: usize = 0x0000_0010_0000_0000;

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

    pub fn checked_pages(self, start: usize, end: usize) -> Option<UserPageRange> {
        self.page_range(start, end)
            .then_some(UserPageRange { start, end })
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

/// A validated half-open aligned range. Mapping occupancy is distinct from
/// hardware presence: x86 PROT_NONE mappings still own or borrow backing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserPageRange {
    start: usize,
    end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameOwnership {
    Owned,
    Borrowed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MappingState {
    Vacant,
    /// A frame-less demand reservation, not backed PROT_NONE or a hole.
    Reserved,
    Mapped(FrameOwnership),
}
impl MappingState {
    pub const fn owns_frame(self) -> bool {
        matches!(self, Self::Mapped(FrameOwnership::Owned))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeRequirement {
    Vacant,
    /// Excludes frame-less reservations; existing x86 behavior is unchanged.
    Mapped,
    /// Includes frame-less reservations; used for explicit retirement only.
    Occupied,
    Owned,
}
impl RangeRequirement {
    pub const fn accepts(self, state: MappingState) -> bool {
        match self {
            Self::Vacant => matches!(state, MappingState::Vacant),
            Self::Mapped => matches!(state, MappingState::Mapped(_)),
            Self::Occupied => !matches!(state, MappingState::Vacant),
            Self::Owned => state.owns_frame(),
        }
    }
}

impl UserPageRange {
    pub const fn start(self) -> usize {
        self.start
    }
    pub const fn end(self) -> usize {
        self.end
    }
    /// Number of bytes in the half-open, page-aligned span.
    pub const fn len(self) -> usize {
        self.end - self.start
    }
    pub fn pages(self) -> impl Iterator<Item = usize> {
        (self.start..self.end).step_by(PAGE_SIZE)
    }
    /// Reject malformed leaves and mixed coverage before any mutation.
    /// Caller pins/exclusively owns the table for preflight and commit.
    pub fn preflight(
        self,
        want: RangeRequirement,
        mut state: impl FnMut(usize) -> Option<MappingState>,
    ) -> Option<()> {
        for page in self.pages() {
            if !want.accepts(state(page)?) {
                return None;
            }
        }
        Some(())
    }

    /// Populate a range one page at a time; on failure hand only the
    /// successfully published prefix to the architecture-specific retirement
    /// callback. No claim is made about locks, TLBs, or failed-page unwind.
    /// A successful callback transfers one mapping's ownership, while a
    /// failed callback must not publish that page.
    pub fn populate<T, E>(
        self,
        owner: &mut T,
        mut map: impl FnMut(&mut T, usize) -> Result<(), E>,
        rollback: impl FnOnce(&mut T, UserPageRange),
    ) -> Result<(), E> {
        for page in self.pages() {
            if let Err(error) = map(owner, page) {
                rollback(
                    owner,
                    UserPageRange {
                        start: self.start,
                        end: page,
                    },
                );
                return Err(error);
            }
        }
        Ok(())
    }
}

/// Shared checked change accounting. Architecture code decides how to
/// deliver the indicated invalidation and retire frames only after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalidation {
    None,
    Page(usize),
    Root,
}
#[derive(Default)]
pub struct ChangedPages {
    first: usize,
    count: usize,
}
impl ChangedPages {
    pub fn add(&mut self, page: usize) {
        debug_assert!(page_aligned(page));
        if self.count == 0 {
            self.first = page;
        }
        self.count = self.count.checked_add(1).expect("user page count overflow");
    }
    pub const fn count(&self) -> usize {
        self.count
    }
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }
    pub const fn invalidation(&self) -> Invalidation {
        match self.count {
            0 => Invalidation::None,
            1 => Invalidation::Page(self.first),
            _ => Invalidation::Root,
        }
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
    #[test]
    fn coverage_distinguishes_borrowed_nonpresent_and_vacant() {
        let span = UserBounds::new(0)
            .checked_pages(PAGE_SIZE, 4 * PAGE_SIZE)
            .unwrap();
        let states = [
            MappingState::Mapped(FrameOwnership::Owned),
            MappingState::Mapped(FrameOwnership::Borrowed),
            MappingState::Vacant,
        ];
        assert!(span
            .preflight(RangeRequirement::Mapped, |page| Some(
                states[page / PAGE_SIZE - 1]
            ))
            .is_none());
        let mapped = UserBounds::new(0)
            .checked_pages(PAGE_SIZE, 3 * PAGE_SIZE)
            .unwrap();
        assert_eq!(
            mapped.preflight(RangeRequirement::Mapped, |page| Some(
                states[page / PAGE_SIZE - 1]
            )),
            Some(())
        );
        assert!(mapped
            .preflight(RangeRequirement::Owned, |page| Some(
                states[page / PAGE_SIZE - 1]
            ))
            .is_none());
        assert!(span.preflight(RangeRequirement::Vacant, |_| None).is_none());
        assert!(!states[1].owns_frame());
    }

    #[test]
    fn frame_less_reservation_is_occupied_but_not_backed() {
        let reserved = MappingState::Reserved;
        assert!(!reserved.owns_frame());
        assert!(!RangeRequirement::Vacant.accepts(reserved));
        assert!(!RangeRequirement::Mapped.accepts(reserved));
        assert!(!RangeRequirement::Owned.accepts(reserved));
        assert!(RangeRequirement::Occupied.accepts(reserved));
        assert!(!RangeRequirement::Occupied.accepts(MappingState::Vacant));
        assert!(RangeRequirement::Occupied.accepts(MappingState::Mapped(FrameOwnership::Owned)));
        assert!(RangeRequirement::Occupied.accepts(MappingState::Mapped(FrameOwnership::Borrowed)));
    }

    #[test]
    fn rollback_exact_prefix_and_checked_invalidation() {
        let range = UserBounds::new(PAGE_SIZE)
            .checked_pages(PAGE_SIZE, 5 * PAGE_SIZE)
            .unwrap();
        let mut states = [0u8; 4];
        let result = range.populate(
            &mut states,
            |s, va| {
                let index = va / PAGE_SIZE - 1;
                if index == 2 {
                    return Err(7);
                }
                s[index] = 1;
                Ok(())
            },
            |s, prefix| {
                assert_eq!(prefix.end(), 3 * PAGE_SIZE);
                for va in prefix.pages() {
                    s[va / PAGE_SIZE - 1] = 0;
                }
            },
        );
        assert_eq!(result, Err(7));
        assert_eq!(states, [0; 4]);
        let result = range.populate(
            &mut states,
            |s, va| {
                s[va / PAGE_SIZE - 1] = 2;
                Ok::<_, u8>(())
            },
            |_, _| panic!("unexpected rollback"),
        );
        assert_eq!(result, Ok(()));
        assert_eq!(states, [2; 4]);
        let mut changes = ChangedPages::default();
        assert_eq!(changes.invalidation(), Invalidation::None);
        changes.add(PAGE_SIZE);
        assert_eq!(changes.invalidation(), Invalidation::Page(PAGE_SIZE));
        changes.add(3 * PAGE_SIZE);
        assert_eq!(changes.invalidation(), Invalidation::Root);
        assert_eq!(changes.count(), 2);
    }
}
