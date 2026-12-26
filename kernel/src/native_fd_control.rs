//! Existing native Fcntl descriptor controls, independent of owner type.
//! Decoding does not establish authority; each actual owner checks the
//! descriptor first and implements backend-specific status effects.
use crate::{
    descriptor_slots::MAX_DESCRIPTOR_SLOTS,
    native_call::numbers::{EINVAL, EOPNOTSUPP},
};

pub(crate) const READ: u32 = 1;
const WRITE: u32 = 2;
pub(crate) const APPEND: u32 = 16;
const NONBLOCK: u32 = 64;
pub(crate) const CREATE_PIPE: u32 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DescriptorControl {
    GetFlags,
    SetCloexec(bool),
    GetStatus,
    SetStatus(StatusUpdate),
    Duplicate { minimum: u32, cloexec: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StatusUpdate(u32);

impl StatusUpdate {
    // The syscall may supply access bits, but they never change the
    // existing shared description's access mode.
    pub(crate) fn apply(self, current: u32) -> u32 {
        (current & (READ | WRITE)) | self.0
    }

    pub(crate) fn nonblocking(self) -> bool {
        self.0 & NONBLOCK != 0
    }
}

impl DescriptorControl {
    // Command 6 is an independent pipe creation request (fd is flags);
    // the actual x86 pipe owner handles it before descriptor lookup.
    pub(crate) fn decode(command: u32, arg: u64) -> Result<Self, i64> {
        Ok(match command {
            0 => Self::GetFlags,
            1 if arg & !1 == 0 => Self::SetCloexec(arg != 0),
            1 => return Err(EINVAL),
            2 => Self::GetStatus,
            3 if arg & !((READ | WRITE | APPEND | NONBLOCK) as u64) == 0 =>
                Self::SetStatus(StatusUpdate(arg as u32 & (APPEND | NONBLOCK))),
            3 => return Err(EOPNOTSUPP),
            4 | 5 if arg < MAX_DESCRIPTOR_SLOTS as u64 => Self::Duplicate {
                minimum: arg as u32,
                cloexec: command == 5,
            },
            4 | 5 => return Err(EINVAL),
            _ => return Err(EOPNOTSUPP),
        })
    }
}
