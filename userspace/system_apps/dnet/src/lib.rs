//! Shared native dnet operator logic. Acquires only an existing process-local
//! NetGrant or the existing supervisor-delivered grant; never creates one.
#![no_std]

extern crate alloc;

use dunit::{env, errno, net::NetGrant, time::{Duration, Instant}, Error, Result};
use libdunit::{self as sys, wait_set};

pub mod probe;

const GRANT_TIMEOUT: Duration = Duration::from_secs(15);

pub fn acquire_grant() -> Result<NetGrant> {
    let deadline = Instant::now()?.checked_add(GRANT_TIMEOUT).ok_or(Error(errno::EINVAL))?;
    acquire_grant_until(deadline)
}

/// The supplied deadline also bounds receipt of unrelated queued IPC messages.
/// Preserve the existing grant origin and ownership checks.
fn acquire_grant_until(deadline: Instant) -> Result<NetGrant> {
    if let Ok(Some(raw)) = env::var("DUNIT_NET_GRANT") {
        if let Ok(h) = raw.parse::<u32>() {
            if h != 0 {
                return NetGrant::from_raw_handle(h);
            }
        }
    }
    let supervisor = env::var("DUNIT_NET_SUPERVISOR")?
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|pid| *pid != 0)
        .ok_or(Error(errno::EACCES))?;
    let mut payload = [0u8; 256];
    loop {
        let rem = deadline.saturating_duration_since(Instant::now()?);
        if rem.is_zero() {
            return Err(Error(errno::EAGAIN));
        }
        let mut sender = 0;
        let mut attachment = 0;
        let got = sys::ipc_recv_handle(&mut payload, &mut sender, &mut attachment);
        if got == errno::EAGAIN {
            wait_set::wait(
                &[wait_set::Interest::ipc(0)],
                &mut [wait_set::Event::default()],
                rem.as_nanos() as u64,
            ).map_err(Error)?;
            continue;
        }
        if got < 0 {
            return Err(Error(got));
        }
        if attachment != 0 {
            sys::handle_close(attachment);
        }
        if sender == supervisor && attachment == 0 && got == 4 {
            return NetGrant::from_raw_handle(u32::from_le_bytes(payload[..4].try_into().unwrap()));
        }
    }
}
