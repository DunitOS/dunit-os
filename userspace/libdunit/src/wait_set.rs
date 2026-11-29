//! Safe, non-consuming native wait-set interface. Readiness is level-triggered.
pub use dunit_wait_abi::*;

/// Wait for interests, returning every ready record in registration order.
/// `timeout_ns` is relative; zero snapshots, INFINITE has no overall deadline.
/// Cancellation uses an ordinary message to a registered own-inbox interest.
pub fn wait(interests: &[Interest], output: &mut [Event], timeout_ns: u64) -> Result<usize, isize> {
    if interests.len() > MAX_INTERESTS
        || output.len() < interests.len()
        || output.len() > MAX_INTERESTS
    {
        return Err(crate::EINVAL);
    }
    let result = crate::syscall6(
        crate::SYSCALL_WAIT_SET_WAIT,
        interests.as_ptr() as usize,
        interests.len(),
        output.as_mut_ptr() as usize,
        output.len(),
        timeout_ns as usize,
        0,
    );
    if result < 0 {
        Err(result)
    } else {
        Ok(result as usize)
    }
}

pub const CTL_ADD: u32 = 1;
pub const CTL_DEL: u32 = 2;
pub const CTL_MOD: u32 = 3;
pub const ONESHOT: u32 = 1u32 << 30;
pub const EDGE: u32 = 1u32 << 31;

/// Persistent O(ready) WaitSet descriptor wrapper.
pub fn create(cloexec: bool) -> Result<u32, isize> {
    let r = crate::syscall1(crate::SYSCALL_WAIT_SET_CREATE, usize::from(cloexec));
    if r < 0 { Err(r) } else { Ok(r as u32) }
}

pub fn ctl(ws_fd: u32, op: u32, kind: u32, object: u64, events: u32, token: u64) -> isize {
    crate::syscall6(
        crate::SYSCALL_WAIT_SET_CTL,
        ws_fd as usize,
        op as usize,
        kind as usize,
        object as usize,
        events as usize,
        token as usize,
    )
}

pub fn poll_fd(ws_fd: u32, output: &mut [Event], deadline_ns: u64) -> Result<usize, isize> {
    let r = crate::syscall6(
        crate::SYSCALL_WAIT_SET_POLL,
        ws_fd as usize,
        output.as_mut_ptr() as usize,
        output.len(),
        deadline_ns as usize,
        0,
        0,
    );
    if r < 0 { Err(r) } else { Ok(r as usize) }
}
