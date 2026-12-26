//! Kernel-owned task identities, independent of architecture and resource
//! ownership. The identity observes a member; it is not an admission ticket,
//! descriptor binding, public capability, or permission to enter hardware.
use core::{
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct TaskIdentity(NonZeroU64);
impl TaskIdentity {
    pub(crate) fn raw(self) -> u64 {
        self.0.get()
    }
}

pub(crate) struct IdentitySequence(AtomicU64);
impl IdentitySequence {
    pub(crate) const fn new() -> Self {
        Self(AtomicU64::new(1))
    }

    /// The production x86 PID allocator retains SeqCst and starts at one.
    /// Exhaustion is terminal instead of wrapping to zero or aliasing a
    /// task that still has a registered waiter/lease.
    pub(crate) fn allocate(&self) -> Option<TaskIdentity> {
        let mut current = self.0.load(Ordering::SeqCst);
        loop {
            let next = current.checked_add(1)?;
            match self
                .0
                .compare_exchange_weak(current, next, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return NonZeroU64::new(current).map(TaskIdentity),
                Err(actual) => current = actual,
            }
        }
    }

    #[cfg(test)]
    pub(crate) const fn near_exhaustion() -> Self {
        Self(AtomicU64::new(u64::MAX - 1))
    }
}

/// A bounded local registry used by ARM's admitted private CPU owner. It
/// stores actual resource-bearing records; removal moves their ownership
/// to the caller, not an arbitrary destructor in a membership lock. Empty
/// storage slots can be reused, but the kernel identity never can.
#[cfg(any(target_arch = "aarch64", test))]
pub(crate) struct BoundedRegistry<T, const N: usize> {
    entries: [Option<(TaskIdentity, T)>; N],
    sequence: &'static IdentitySequence,
}
#[cfg(any(target_arch = "aarch64", test))]
impl<T, const N: usize> BoundedRegistry<T, N> {
    pub(crate) const fn new(sequence: &'static IdentitySequence) -> Self {
        Self {
            entries: [const { None }; N],
            sequence,
        }
    }

    pub(crate) fn insert(&mut self, value: T) -> Result<TaskIdentity, T> {
        let Some(slot) = self.entries.iter_mut().find(|e| e.is_none()) else {
            return Err(value);
        };
        let Some(id) = self.sequence.allocate() else {
            return Err(value);
        };
        *slot = Some((id, value));
        Ok(id)
    }
    pub(crate) fn get(&self, id: TaskIdentity) -> Option<&T> {
        self.entries
            .iter()
            .flatten()
            .find(|(key, _)| *key == id)
            .map(|(_, value)| value)
    }
    pub(crate) fn get_mut(&mut self, id: TaskIdentity) -> Option<&mut T> {
        self.entries
            .iter_mut()
            .flatten()
            .find(|(key, _)| *key == id)
            .map(|(_, value)| value)
    }
    pub(crate) fn remove(&mut self, id: TaskIdentity) -> Option<T> {
        self.entries
            .iter_mut()
            .find(|e| e.as_ref().is_some_and(|(key, _)| *key == id))?
            .take()
            .map(|(_, value)| value)
    }
    pub(crate) fn iter(&self) -> impl Iterator<Item = (TaskIdentity, &T)> {
        self.entries.iter().flatten().map(|(id, r)| (*id, r))
    }
    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = (TaskIdentity, &mut T)> {
        self.entries.iter_mut().flatten().map(|(id, r)| (*id, r))
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.iter().all(Option::is_none)
    }
}
