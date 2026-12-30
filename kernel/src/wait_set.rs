//! Persistent O(ready) WaitSet registry backing both native syscalls
//! (`WaitSetCreate`/`WaitSetCtl`/`WaitSetPoll`) and POSIX `epoll`.
use crate::process::{self, FdTarget, ProcessError, ProcessId};
use crate::sync::SpinLock;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use dunit_wait_abi::*;

pub const WAITSET_CLOEXEC: u32 = 1;
pub const WAITSET_CTL_ADD: u32 = 1;
pub const WAITSET_CTL_DEL: u32 = 2;
pub const WAITSET_CTL_MOD: u32 = 3;
pub const WAITSET_ONESHOT: u32 = 1u32 << 30;
pub const WAITSET_EDGE: u32 = 1u32 << 31;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SourceKey {
    Pipe(u64),
    LocalPacket,
    Socket(u64),
    Packet(u64),
    Terminal,
    Ipc(ProcessId),
    Process(ProcessId),
    WaitSet(u64),
    DisplayFence(u64),
    AlwaysReady,
}

impl SourceKey {
    fn is_poll_multiplexed(self) -> bool {
        matches!(
            self,
            Self::LocalPacket | Self::Socket(_)
                | Self::Packet(_)
                | Self::Terminal
                | Self::WaitSet(_)
                | Self::DisplayFence(_)
        )
    }
}

#[derive(Clone)]
struct Registered {
    kind: u32,
    object: u64,
    fd_identity: u64,
    source: SourceKey,
    interest: u32,
    edge: bool,
    oneshot: bool,
    armed: bool,
    token: u64,
    in_ready: bool,
    dirty_epoch: u64,
}

#[derive(Clone)]
struct PoppedCandidate {
    key: (u32, u64),
    kind: u32,
    object: u64,
    fd_identity: u64,
    interest: u32,
    edge: bool,
    oneshot: bool,
    token: u64,
    pop_epoch: u64,
}

struct PersistentSet {
    owner: ProcessId,
    entries: BTreeMap<(u32, u64), Registered>,
    ready_queue: VecDeque<(u32, u64)>,
}

struct Registry {
    next_id: u64,
    sets: BTreeMap<u64, PersistentSet>,
    subscribers: BTreeMap<SourceKey, Vec<(u64, (u32, u64))>>,
}

impl Registry {
    const fn new() -> Self {
        Self {
            next_id: 1,
            sets: BTreeMap::new(),
            subscribers: BTreeMap::new(),
        }
    }

    fn add_subscriber(&mut self, source: SourceKey, ws_id: u64, key: (u32, u64)) {
        if matches!(source, SourceKey::AlwaysReady) {
            return;
        }
        let list = self.subscribers.entry(source).or_default();
        if !list.contains(&(ws_id, key)) {
            list.push((ws_id, key));
        }
    }

    fn remove_subscriber(&mut self, source: SourceKey, ws_id: u64, key: (u32, u64)) {
        if let Some(list) = self.subscribers.get_mut(&source) {
            list.retain(|item| *item != (ws_id, key));
            if list.is_empty() {
                self.subscribers.remove(&source);
            }
        }
    }

    fn push_ready_if_armed(&mut self, ws_id: u64, key: (u32, u64)) -> bool {
        let Some(set) = self.sets.get_mut(&ws_id) else {
            return false;
        };
        let Some(entry) = set.entries.get_mut(&key) else {
            return false;
        };
        entry.dirty_epoch = entry.dirty_epoch.wrapping_add(1);
        if entry.armed && !entry.in_ready {
            entry.in_ready = true;
            set.ready_queue.push_back(key);
            true
        } else {
            false
        }
    }
}

static REGISTRY: SpinLock<Registry> = SpinLock::new(Registry::new());

pub fn create(owner: ProcessId) -> u64 {
    let mut reg = REGISTRY.lock();
    let id = reg.next_id;
    reg.next_id = id.checked_add(1).expect("wait_set id exhausted");
    reg.sets.insert(
        id,
        PersistentSet {
            owner,
            entries: BTreeMap::new(),
            ready_queue: VecDeque::new(),
        },
    );
    id
}

pub fn destroy(ws_id: u64) {
    let mut reg = REGISTRY.lock();
    if let Some(set) = reg.sets.remove(&ws_id) {
        for (key, entry) in set.entries {
            reg.remove_subscriber(entry.source, ws_id, key);
        }
    }
}

pub fn has_ready_hint(ws_id: u64) -> bool {
    let reg = REGISTRY.lock();
    reg.sets
        .get(&ws_id)
        .is_some_and(|set| !set.ready_queue.is_empty())
}

pub fn notify_pipe(id: u64, mask: u32) {
    let mut wake = false;
    {
        let mut reg = REGISTRY.lock();
        if let Some(targets) = reg.subscribers.get(&SourceKey::Pipe(id)).cloned() {
            for (ws_id, key) in targets {
                let matches = reg
                    .sets
                    .get(&ws_id)
                    .and_then(|set| set.entries.get(&key))
                    .is_some_and(|e| e.interest & mask != 0);
                if matches && reg.push_ready_if_armed(ws_id, key) {
                    wake = true;
                }
            }
        }
    }
    if wake {
        process::wake_wait_set_waiters();
    }
}

fn publish_source(source: SourceKey) {
    let mut reg = REGISTRY.lock();
    if let Some(targets) = reg.subscribers.get(&source).cloned() {
        for (ws_id, key) in targets {
            reg.push_ready_if_armed(ws_id, key);
        }
    }
}

/// IPC registration can only name the owning process's inbox. The sender
/// wakes that owner's wait registrations after publishing the ready hint.
pub fn publish_ipc(owner: ProcessId) {
    publish_source(SourceKey::Ipc(owner));
}

pub fn notify_poll_sources() {
    let mut wake = false;
    {
        let mut reg = REGISTRY.lock();
        let keys: Vec<SourceKey> = reg
            .subscribers
            .keys()
            .copied()
            .filter(|k| k.is_poll_multiplexed())
            .collect();
        for src in keys {
            if let Some(targets) = reg.subscribers.get(&src).cloned() {
                for (ws_id, key) in targets {
                    if reg.push_ready_if_armed(ws_id, key) {
                        wake = true;
                    }
                }
            }
        }
    }
    let _ = wake;
}

pub fn notify_process_exits() {
    let keys: Vec<SourceKey> = {
        let reg = REGISTRY.lock();
        reg.subscribers
            .keys()
            .copied()
            .filter(|k| matches!(k, SourceKey::Process(_)))
            .collect()
    };
    for key in keys {
        publish_source(key);
    }
}

fn source_for_descriptor(fd: u32) -> Result<(SourceKey, u64), i64> {
    let entry = process::get_fd(fd).ok_or(crate::syscall::EBADF)?;
    let src = match entry.target {
        FdTarget::Vfs(_) => SourceKey::AlwaysReady,
        FdTarget::Pipe { id, .. } => SourceKey::Pipe(id),
        FdTarget::LocalPacket => SourceKey::LocalPacket,
        FdTarget::SealedBuffer => return Err(crate::syscall::EOPNOTSUPP),
        FdTarget::NetSocket { token } | FdTarget::NetService { token } => SourceKey::Socket(token),
        FdTarget::Packet { generation, .. } => SourceKey::Packet(generation),
        FdTarget::Stdin | FdTarget::Stdout | FdTarget::Stderr => SourceKey::Terminal,
        FdTarget::WaitSet { id } => SourceKey::WaitSet(id),
        FdTarget::DisplayFence { seq } => SourceKey::DisplayFence(seq),
    };
    Ok((src, entry.identity))
}

fn probe_candidate(owner: ProcessId, cand: &PoppedCandidate) -> (u32, u64, bool) {
    match cand.kind {
        DESCRIPTOR => match process::get_fd_matching(cand.object as u32, cand.fd_identity) {
            Some(entry) => {
                let events = crate::syscall::native_fd::readiness_for(&entry, cand.interest as u16)
                    as u32;
                (events, 0, false)
            }
            _ => (0, 0, true),
        },
        IPC => {
            let has = crate::ipc::has_messages(owner);
            (if has { READ } else { 0 }, 0, false)
        }
        PROCESS => match process::child_exit_snapshot(ProcessId(cand.object)) {
            Ok(Some(status)) => {
                let data = ((status.kind as u32 as u64) << 32) | (status.code as u32 as u64);
                (EXITED, data, false)
            }
            Ok(None) => (0, 0, false),
            Err(_) => (HANGUP | ERROR, 0, false),
        },
        _ => (0, 0, true),
    }
}

pub fn ctl(
    owner: ProcessId,
    ws_id: u64,
    op: u32,
    kind: u32,
    object: u64,
    raw_events: u32,
    token: u64,
) -> i64 {
    let flags = raw_events & (WAITSET_EDGE | WAITSET_ONESHOT);
    let interest = raw_events & !(WAITSET_EDGE | WAITSET_ONESHOT);
    if !matches!(op, WAITSET_CTL_ADD | WAITSET_CTL_DEL | WAITSET_CTL_MOD) {
        return crate::syscall::EINVAL;
    }
    if op == WAITSET_CTL_DEL {
        let mut reg = REGISTRY.lock();
        let Some(set) = reg.sets.get_mut(&ws_id) else {
            return crate::syscall::EBADF;
        };
        if set.owner != owner {
            return crate::syscall::EPERM;
        }
        let key = (kind, object);
        let Some(old) = set.entries.remove(&key) else {
            return crate::syscall::ENOENT;
        };
        set.ready_queue.retain(|k| *k != key);
        reg.remove_subscriber(old.source, ws_id, key);
        return 0;
    }

    let edge = flags & WAITSET_EDGE != 0;
    let oneshot = flags & WAITSET_ONESHOT != 0;
    let (source, fd_identity) = match kind {
        DESCRIPTOR => {
            if object > u32::MAX as u64 || interest & !(READ | WRITE) != 0 {
                return crate::syscall::EINVAL;
            }
            match source_for_descriptor(object as u32) {
                Ok(pair) => pair,
                Err(e) => return e,
            }
        }
        IPC => {
            if object != 0 || interest & !READ != 0 {
                return crate::syscall::EINVAL;
            }
            (SourceKey::Ipc(owner), 0)
        }
        PROCESS => {
            if object == 0 || object > u32::MAX as u64 || interest & !EXITED != 0 {
                return crate::syscall::EINVAL;
            }
            if let Err(e) = process::child_exit_snapshot(ProcessId(object)) {
                return match e {
                    ProcessError::NotChild => crate::syscall::ECHILD,
                    ProcessError::NoSuchProcess => crate::syscall::ESRCH,
                    _ => crate::syscall::EINVAL,
                };
            }
            (SourceKey::Process(ProcessId(object)), 0)
        }
        _ => return crate::syscall::EINVAL,
    };

    let cand = PoppedCandidate {
        key: (kind, object),
        kind,
        object,
        fd_identity,
        interest,
        edge,
        oneshot,
        token,
        pop_epoch: 0,
    };
    let (initial_events, _, _) = probe_candidate(owner, &cand);

    let mut reg = REGISTRY.lock();
    let Some(set) = reg.sets.get_mut(&ws_id) else {
        return crate::syscall::EBADF;
    };
    if set.owner != owner {
        return crate::syscall::EPERM;
    }
    let key = (kind, object);
    if op == WAITSET_CTL_ADD && set.entries.contains_key(&key) {
        return crate::syscall::EEXIST;
    }
    if op == WAITSET_CTL_MOD {
        let Some(old) = set.entries.remove(&key) else {
            return crate::syscall::ENOENT;
        };
        set.ready_queue.retain(|k| *k != key);
        let old_src = old.source;
        reg.remove_subscriber(old_src, ws_id, key);
    }
    let set = reg.sets.get_mut(&ws_id).unwrap();
    let ready_now = initial_events != 0 || matches!(source, SourceKey::AlwaysReady);
    if ready_now {
        set.ready_queue.push_back(key);
    }
    set.entries.insert(
        key,
        Registered {
            kind,
            object,
            fd_identity,
            source,
            interest,
            edge,
            oneshot,
            armed: true,
            token,
            in_ready: ready_now,
            dirty_epoch: 0,
        },
    );
    reg.add_subscriber(source, ws_id, key);
    0
}

/// Drain up to `max_events` ready items in O(ready) without scanning idle fds.
pub fn poll_ready(owner: ProcessId, ws_id: u64, max_events: usize) -> Result<Vec<Event>, i64> {
    if max_events == 0 {
        return Err(crate::syscall::EINVAL);
    }
    let mut out = Vec::new();
    let mut requeue = Vec::new();

    loop {
        let remaining = max_events.saturating_sub(out.len());
        if remaining == 0 {
            break;
        }
        let batch: Vec<PoppedCandidate> = {
            let mut reg = REGISTRY.lock();
            let Some(set) = reg.sets.get_mut(&ws_id) else {
                return Err(crate::syscall::EBADF);
            };
            if set.owner != owner {
                return Err(crate::syscall::EPERM);
            }
            let mut popped = Vec::with_capacity(remaining.min(set.ready_queue.len()));
            while popped.len() < remaining {
                let Some(key) = set.ready_queue.pop_front() else {
                    break;
                };
                if let Some(entry) = set.entries.get_mut(&key) {
                    if !entry.armed {
                        entry.in_ready = false;
                        continue;
                    }
                    popped.push(PoppedCandidate {
                        key,
                        kind: entry.kind,
                        object: entry.object,
                        fd_identity: entry.fd_identity,
                        interest: entry.interest,
                        edge: entry.edge,
                        oneshot: entry.oneshot,
                        token: entry.token,
                        pop_epoch: entry.dirty_epoch,
                    });
                }
            }
            popped
        };

        if batch.is_empty() {
            break;
        }

        let mut stale = Vec::new();
        let mut clear_in_ready = Vec::new();
        let mut disarm = Vec::new();

        for cand in &batch {
            let (events, data, is_stale) = probe_candidate(owner, cand);
            if is_stale {
                stale.push(cand.key);
            } else if events != 0 {
                out.push(Event {
                    token: cand.token,
                    events,
                    reserved: 0,
                    data,
                });
                if cand.oneshot {
                    disarm.push(cand.key);
                } else if !cand.edge {
                    requeue.push(cand.key);
                } else {
                    clear_in_ready.push((cand.key, cand.pop_epoch));
                }
            } else {
                clear_in_ready.push((cand.key, cand.pop_epoch));
            }
        }

        if !stale.is_empty() || !clear_in_ready.is_empty() || !disarm.is_empty() {
            let mut reg = REGISTRY.lock();
            if let Some(set) = reg.sets.get_mut(&ws_id) {
                let mut srcs_to_rm = Vec::new();
                for key in stale {
                    if let Some(old) = set.entries.remove(&key) {
                        srcs_to_rm.push((old.source, key));
                    }
                }
                for (key, pop_epoch) in clear_in_ready {
                    if let Some(entry) = set.entries.get_mut(&key) {
                        if entry.dirty_epoch != pop_epoch && entry.armed {
                            entry.in_ready = true;
                            set.ready_queue.push_back(key);
                        } else {
                            entry.in_ready = false;
                        }
                    }
                }
                for key in disarm {
                    if let Some(entry) = set.entries.get_mut(&key) {
                        entry.armed = false;
                        entry.in_ready = false;
                    }
                }
                for (src, key) in srcs_to_rm {
                    reg.remove_subscriber(src, ws_id, key);
                }
            }
        }
    }

    if !requeue.is_empty() {
        let mut reg = REGISTRY.lock();
        if let Some(set) = reg.sets.get_mut(&ws_id) {
            for key in requeue {
                if let Some(entry) = set.entries.get_mut(&key) {
                    if entry.armed {
                        entry.in_ready = true;
                        set.ready_queue.push_back(key);
                    } else {
                        entry.in_ready = false;
                    }
                }
            }
        }
    }

    Ok(out)
}
