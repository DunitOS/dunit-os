//! Boot-scoped mutation policy for one mounted Data backend. Not an on-disk ACL.
use super::{canonical_path, owned_path, DirEntry, Result, String, Vec, VfsError, PATH_SIZE};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WriteAuthority { Ambient, Managed(usize) }

pub(super) struct ManagedDomains {
    roots: Vec<String>,
    sealed: bool,
}

fn within(root: &str, path: &str) -> bool {
    root.is_empty() || root == path || path.strip_prefix(root).is_some_and(|tail| tail.starts_with('/'))
}

impl ManagedDomains {
    const MAX_DOMAINS: usize = 8;
    pub(super) const fn new() -> Self { Self { roots: Vec::new(), sealed: false } }
    pub(super) fn is_sealed(&self) -> bool { self.sealed }
    pub(super) fn is_configured(&self) -> bool { !self.roots.is_empty() }
    pub(super) fn seal(&mut self) { self.sealed = true; }
    pub(super) fn root(&self, id: usize) -> Result<&str> {
        self.roots.get(id).map(String::as_str).ok_or(VfsError::PermissionDenied)
    }
    pub(super) fn prepare(roots: &[&str]) -> Result<Self> {
        if roots.is_empty() || roots.len() > Self::MAX_DOMAINS { return Err(VfsError::InvalidPath); }
        let mut table = Self::new();
        table.roots.try_reserve_exact(roots.len()).map_err(|_| VfsError::OutOfMemory)?;
        for &root in roots {
            if root.len() > PATH_SIZE || !canonical_path(root)
                || root.split('/').any(|p| p.len() > DirEntry::NAME_CAPACITY)
                || table.roots.iter().any(|old| within(old, root) || within(root, old)) {
                return Err(VfsError::InvalidPath);
            }
            table.roots.push(owned_path(root)?);
        }
        Ok(table)
    }
    pub(super) fn authorize(&self, path: &str, authority: WriteAuthority, mutating: bool) -> Result<()> {
        if self.roots.is_empty() {
            return if authority == WriteAuthority::Ambient { Ok(()) } else { Err(VfsError::PermissionDenied) };
        }
        if !path.is_empty() && !canonical_path(path) { return Err(VfsError::InvalidPath); }
        let domain = self.roots.iter().position(|root| within(root, path));
        let allowed = match authority {
            WriteAuthority::Ambient => !mutating || domain.is_none(),
            WriteAuthority::Managed(id) => domain == Some(id),
        };
        if allowed { Ok(()) } else { Err(VfsError::PermissionDenied) }
    }
    pub(super) fn mutation(&self, path: &str, authority: WriteAuthority, structure: bool) -> Result<()> {
        self.authorize(path, authority, true)?;
        // No root or ancestor may be moved, deleted, or replaced, even by its owner.
        if structure && self.roots.iter().any(|root| within(path, root)) {
            return Err(VfsError::PermissionDenied);
        }
        Ok(())
    }
}
