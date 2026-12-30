//! Private, unnamed, capability-style local packet endpoints. The only
//! references to an endpoint are the owning descriptor and its pinned copies.
//! No global endpoint registry, address, PID route or descriptor attachments.
use alloc::{collections::VecDeque, sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicUsize, Ordering};
use crate::native_call::numbers::{EAGAIN, ENFILE, ENOMEM, EMSGSIZE, EPIPE};
use crate::sync::SpinLock;

pub(crate) const MAX_PACKET: usize = 4096;
pub(crate) const QUEUE_LIMIT: usize = 8;
const PAIR_LIMIT: usize = 128;
static LIVE_PAIRS: AtomicUsize = AtomicUsize::new(0);

struct State {
    open: [bool; 2],
    incoming: [VecDeque<Vec<u8>>; 2],
}
struct Pair { state: SpinLock<State> }
impl Drop for Pair {
    fn drop(&mut self) { LIVE_PAIRS.fetch_sub(1, Ordering::SeqCst); }
}

pub(crate) struct Endpoint { pair: Arc<Pair>, side: usize }
impl core::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LocalEndpoint").finish_non_exhaustive()
    }
}

pub(crate) fn create() -> Result<[Arc<Endpoint>; 2], i64> {
    let mut incoming = [VecDeque::new(), VecDeque::new()];
    for queue in &mut incoming {
        queue.try_reserve_exact(QUEUE_LIMIT).map_err(|_| ENOMEM)?;
    }
    LIVE_PAIRS.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
        (n < PAIR_LIMIT).then_some(n + 1)
    }).map_err(|_| ENFILE)?;
    let pair = Arc::new(Pair { state: SpinLock::new(State { open: [true; 2], incoming }) });
    Ok([Arc::new(Endpoint { pair: pair.clone(), side: 0 }), Arc::new(Endpoint { pair, side: 1 })])
}

impl Endpoint {
    /// A complete checked user copy is owned by the kernel before enqueue.
    /// Payload allocation and destruction are outside the pair lock.
    pub(crate) fn send(&self, data: Vec<u8>) -> Result<usize, i64> {
        let len = data.len();
        if len == 0 || len > MAX_PACKET { return Err(EMSGSIZE); }
        {
            let mut s = self.pair.state.lock();
            let peer = 1 - self.side;
            if !s.open[peer] { return Err(EPIPE); }
            let queue = &mut s.incoming[peer];
            if queue.len() == QUEUE_LIMIT { return Err(EAGAIN); }
            queue.push_back(data);
        }
        crate::process::wake_poll_waiters();
        Ok(len)
    }

    /// The caller pins writable ordinary user memory before taking this
    /// lock. Never dequeue an undersized destination or a failed copy.
    pub(crate) fn receive(&self, capacity: usize, copy: impl FnOnce(&[u8])) -> Result<Option<Vec<u8>>, i64> {
        let packet = {
            let mut s = self.pair.state.lock();
            let queue = &s.incoming[self.side];
            let Some(packet) = queue.front() else {
                return if s.open[1 - self.side] { Err(EAGAIN) } else { Ok(None) };
            };
            if packet.len() > capacity { return Err(EMSGSIZE); }
            copy(packet);
            s.incoming[self.side].pop_front().expect("front remains under lock")
        };
        Ok(Some(packet))
    }

    /// (readable, writable, peer_closed); no lookup outside this pair.
    pub(crate) fn readiness(&self) -> (bool, bool, bool) {
        let s = self.pair.state.lock();
        let peer = 1 - self.side;
        (!s.incoming[self.side].is_empty() || !s.open[peer], s.open[peer] && s.incoming[peer].len() < QUEUE_LIMIT, !s.open[peer])
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        let retired = {
            let mut s = self.pair.state.lock();
            s.open[self.side] = false;
            core::mem::take(&mut s.incoming[self.side])
        };
        drop(retired);
        crate::process::wake_poll_waiters();
    }
}
