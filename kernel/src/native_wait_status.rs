//! Existing native WaitProcess/ThreadJoin status bytes and nonblocking
//! child-selection semantics. Membership and wait authority belong to the
//! caller's actual registry; this module neither creates a Process nor
//! grants reaping rights.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaitStatus {
    pub kind: i32,
    pub code: i32,
}
impl WaitStatus {
    pub(crate) const SIZE: usize = 8;
    pub(crate) fn bytes(self) -> [u8; Self::SIZE] {
        let mut out = [0; Self::SIZE];
        out[..4].copy_from_slice(&self.kind.to_le_bytes());
        out[4..].copy_from_slice(&self.code.to_le_bytes());
        out
    }
}
const _: () = assert!(core::mem::size_of::<WaitStatus>() == WaitStatus::SIZE);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChildWaitError {
    NoChild,
    NotReady,
}

/// The owner has already filtered by the authenticated parent and requested
/// identity. Skip still-running children; return the first finished match in
/// existing iteration order. Distinguish EAGAIN from ECHILD. Callers remain
/// responsible for exact resource retirement/consume and user-copy checks.
pub(crate) fn select_ready<K>(
    matching: impl IntoIterator<Item = (K, bool)>,
) -> Result<K, ChildWaitError> {
    let mut matched = false;
    for (key, ready) in matching {
        matched = true;
        if ready {
            return Ok(key);
        }
    }
    Err(if matched {
        ChildWaitError::NotReady
    } else {
        ChildWaitError::NoChild
    })
}
