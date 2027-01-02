//! Architecture-neutral local descriptor-slot storage. Binding IDs describe
//! one slot installation, not target authority or transferable capabilities.
//! Backend grants/refcounts and task locks remain with the owning process or
//! private task. Replacement/removal returns owned entries for retirement.
use alloc::collections::BTreeMap;
use core::sync::atomic::{AtomicU64, Ordering};

pub(crate) const MAX_DESCRIPTOR_SLOTS: u32 = 1024;
static NEXT_BINDING: AtomicU64 = AtomicU64::new(1);

/// Keep the existing native descriptor generation allocator and its opaque
/// u64 semantics. The number is never exposed as a syscall permission.
pub(crate) fn fresh_binding() -> u64 {
    NEXT_BINDING.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DescriptorSlot(u32);
impl DescriptorSlot {
    pub(crate) fn new(fd: u32) -> Option<Self> {
        (fd < MAX_DESCRIPTOR_SLOTS).then_some(Self(fd))
    }
    pub(crate) fn number(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlotError {
    Invalid,
    Full,
}

/// The owner remains responsible for target authority/refcounts. A self
/// duplicate is a no-op (including the original binding and CLOEXEC state).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DupDestination {
    Same,
    Install(DescriptorSlot),
}

/// The target-specific entry retains its own rights, open description,
/// flags, endpoint, etc. Publishing an entry always refreshes its binding.
pub(crate) trait DescriptorBinding {
    fn binding(&self) -> u64;
    fn set_binding(&mut self, identity: u64);
}

// Not Clone: an owner table must never acquire implicit duplicate grants.
// Explicit inheritance/duplication remains the caller's authority operation.
pub(crate) struct DescriptorSlots<E> {
    entries: BTreeMap<u32, E>,
}

impl<E> Default for DescriptorSlots<E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<E> DescriptorSlots<E> {
    pub(crate) fn new() -> Self {
        Self { entries: BTreeMap::new() }
    }

    /// The actual owner must hold exclusive task/scope access until it
    /// installs this slot; the number alone confers no authority.
    pub(crate) fn first_free(&self, minimum: u32) -> Result<DescriptorSlot, SlotError> {
        self.first_free_in(minimum..MAX_DESCRIPTOR_SLOTS)
    }

    /// Plan two vacant slots under one exclusive owner scope. A single
    /// vacancy is a full pair request, and the table is unchanged on failure.
    pub(crate) fn first_free_pair(&self) -> Result<[DescriptorSlot; 2], SlotError> {
        let first = self.first_free(0)?;
        let second = self.first_free(first.number() + 1).map_err(|_| SlotError::Full)?;
        Ok([first, second])
    }

    fn first_free_in(&self, mut allowed: core::ops::Range<u32>) -> Result<DescriptorSlot, SlotError> {
        if allowed.start >= allowed.end || allowed.end > MAX_DESCRIPTOR_SLOTS {
            return Err(SlotError::Invalid);
        }
        allowed.find(|fd| !self.entries.contains_key(fd))
            .map(DescriptorSlot).ok_or(SlotError::Full)
    }

    fn validate_dup_source(&self, old: u32, allowed: &core::ops::Range<u32>) -> Result<(), SlotError> {
        if allowed.start >= allowed.end || allowed.end > MAX_DESCRIPTOR_SLOTS
            || !allowed.contains(&old) || self.get(&old).is_none() {
            return Err(SlotError::Invalid);
        }
        Ok(())
    }

    /// Plan dup/dup2 while the owner holds exclusive table access. A caller
    /// can admit only a subrange without making any other slot transferable.
    /// No references are cloned and no binding changes on planning failure.
    pub(crate) fn dup_destination(
        &self,
        old: u32,
        new: Option<u32>,
        allowed: core::ops::Range<u32>,
    ) -> Result<DupDestination, SlotError> {
        self.validate_dup_source(old, &allowed)?;
        let slot = if let Some(new) = new {
            if !allowed.contains(&new) { return Err(SlotError::Invalid); }
            if new == old { return Ok(DupDestination::Same); }
            DescriptorSlot(new)
        } else {
            // A full admitted subrange remains full even if another (possibly
            // protected) slot in the larger table happens to be vacant.
            self.first_free_in(allowed)?
        };
        Ok(DupDestination::Install(slot))
    }

    /// Fcntl duplicate-from-minimum must find a vacant slot, never replace.
    /// A valid ABI minimum below the admitted range is clamped upward; a
    /// valid minimum beyond the range has no available slots.
    pub(crate) fn dup_from_minimum(
        &self,
        old: u32,
        minimum: u32,
        allowed: core::ops::Range<u32>,
    ) -> Result<DescriptorSlot, SlotError> {
        self.validate_dup_source(old, &allowed)?;
        if minimum >= MAX_DESCRIPTOR_SLOTS { return Err(SlotError::Invalid); }
        let start = minimum.max(allowed.start);
        if start >= allowed.end { return Err(SlotError::Full); }
        self.first_free_in(start..allowed.end)
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
    pub(crate) fn get(&self, fd: &u32) -> Option<&E> {
        self.entries.get(fd)
    }
    pub(crate) fn get_mut(&mut self, fd: &u32) -> Option<&mut E> {
        self.entries.get_mut(fd)
    }
    pub(crate) fn contains_key(&self, fd: &u32) -> bool {
        self.entries.contains_key(fd)
    }
    pub(crate) fn remove(&mut self, fd: &u32) -> Option<E> {
        self.entries.remove(fd)
    }
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&u32, &E)> {
        self.entries.iter()
    }
    pub(crate) fn values(&self) -> impl Iterator<Item = &E> {
        self.entries.values()
    }
    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut E> {
        self.entries.values_mut()
    }
}

impl<E: DescriptorBinding> DescriptorSlots<E> {
    /// Install or replace an actual bounded slot. The displaced owning
    /// entry must be retired according to the caller's existing policy.
    #[must_use]
    pub(crate) fn install(&mut self, slot: DescriptorSlot, mut entry: E) -> Option<E> {
        entry.set_binding(fresh_binding());
        self.entries.insert(slot.0, entry)
    }

    /// A readiness observation may only reach the same binding, never a
    /// later target which reused the numeric descriptor.
    pub(crate) fn get_matching(&self, fd: u32, identity: u64) -> Option<&E> {
        self.get(&fd).filter(|entry| entry.binding() == identity)
    }
}

impl<E> IntoIterator for DescriptorSlots<E> {
    type Item = (u32, E);
    type IntoIter = alloc::collections::btree_map::IntoIter<u32, E>;
    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}
