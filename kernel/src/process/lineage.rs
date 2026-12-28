//! An opaque, boot-local userspace lineage identity. It is not a PID, account,
//! privilege, capability, or filesystem permission. Kernel code chooses its
//! origin; the ABI can only observe the current registered owner's identity.
use crate::task_identity::{IdentitySequence, TaskIdentity};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Principal(TaskIdentity);

impl Principal {
    pub(crate) fn wire(self) -> i64 {
        // Only positive, representable service results are ever constructed.
        self.0.raw() as i64
    }
}

pub(super) struct PrincipalSequence(IdentitySequence);

impl PrincipalSequence {
    pub(super) const fn new() -> Self {
        Self(IdentitySequence::new())
    }

    pub(super) fn mint_root(&self) -> Option<Principal> {
        let identity = self.0.allocate()?;
        i64::try_from(identity.raw()).ok()?;
        Some(Principal(identity))
    }
}

/// No userspace argument may choose a new root or provide an inherited token.
/// A missing registered owner cannot be treated as a kernel-root launch.
#[derive(Clone, Copy)]
pub(super) enum LaunchOrigin {
    KernelRoot,
    Inherited(Principal),
    MissingOwner,
}

impl LaunchOrigin {
    pub(super) fn principal(self, sequence: &PrincipalSequence) -> Option<Principal> {
        match self {
            Self::KernelRoot => sequence.mint_root(),
            Self::Inherited(principal) => Some(principal),
            Self::MissingOwner => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_roots_differ_and_inherited_values_do_not_mint() {
        let sequence = PrincipalSequence::new();
        let a = LaunchOrigin::KernelRoot.principal(&sequence).unwrap();
        let child = LaunchOrigin::Inherited(a).principal(&sequence).unwrap();
        let grandchild = LaunchOrigin::Inherited(child).principal(&sequence).unwrap();
        assert_eq!(a, child);
        assert_eq!(a, grandchild);
        assert!(LaunchOrigin::MissingOwner.principal(&sequence).is_none());
        let b = LaunchOrigin::KernelRoot.principal(&sequence).unwrap();
        assert_ne!(a, b);
        assert_eq!(b.wire(), a.wire() + 1);
    }

    #[test]
    fn unrepresentable_identity_refuses_without_wrap_or_alias() {
        let sequence = PrincipalSequence(IdentitySequence::near_exhaustion());
        assert!(sequence.mint_root().is_none());
        assert!(sequence.mint_root().is_none());
        assert!(sequence.mint_root().is_none());
    }
}
