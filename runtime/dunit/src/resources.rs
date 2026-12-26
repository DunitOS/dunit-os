//! Opt-in local resource ownership observations over the native SDK.
//!
//! IDs are diagnostic, never usable as handles, fds or process authority. The
//! graph owns no resources and does not enumerate other SDK or raw ABI users.
//! Legacy owners and their native errors/cleanup remain unchanged.
use crate::{
    fs::{File, Metadata, OpenOptions, SeekFrom},
    io::{Read, Write},
    process::{Child, ExitStatus},
    pty::Pty,
    time::Duration,
    Error, Result,
};
use alloc::{rc::Rc, vec::Vec};
use core::{
    cell::RefCell,
    marker::PhantomData,
    sync::atomic::{AtomicU64, Ordering},
};

#[cfg(feature = "gui")]
#[path = "resources_window.rs"]
mod gui;
#[cfg(feature = "gui")]
pub use gui::TrackedWindow;
#[path = "resources_net.rs"]
mod net;
pub use net::{TrackedNetGrant, TrackedTcpStream, TrackedUdpSocket};

pub const MAX_OBSERVATIONS: usize = 1024;
static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

/// Unique within this process's graph sessions, not a kernel object identity.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct ResourceId {
    session: u64,
    sequence: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    File,
    Child,
    Pty,
    NetGrant,
    TcpStream,
    UdpSocket,
    #[cfg(feature = "gui")]
    Window,
    #[cfg(feature = "gui")]
    Surface,
}

/// State of this SDK wrapper's observation, not the underlying object.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ownership {
    Held,
    /// Existing consuming close was called (even on error), or a protocol
    /// retirement acknowledgement was actually observed.
    Consumed,
    /// Owner was returned to the caller, outside graph observation.
    HandedOff,
    /// Ordinary destructor ran; does not assert kernel cleanup or child exit.
    WrapperDropped,
    /// A bounded observer lost the sequence; no release was inferred.
    #[cfg(feature = "gui")]
    ObservationLost,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Unobserved,
    CloseConfirmed,
    CloseFailed(Error),
    /// An actual SDK wait returned a reaped status (possibly already cached).
    ReapStatusObserved(ExitStatus),
    /// Existing TCP construction completed; not a current peer-liveness assertion.
    TcpConnectAcknowledged,
    /// Actual nonempty read returned EOF. The local descriptor is still owned.
    TcpReadEofObserved,
    /// Native write-side shutdown accepted, not a wire FIN acknowledgement.
    TcpWriteShutdownAcknowledged,
    UdpOpenAcknowledged,
    /// UDP peer configuration accepted; no transport handshake is asserted.
    UdpPeerConfigured,
    /// Most recent observed socket operation failure; no retirement implied.
    SocketOperationFailed(Error),
    /// A real stored error was returned by the existing take_error operation.
    SocketErrorObserved(Error),
    #[cfg(feature = "gui")]
    WindowOpenAcknowledged,
    #[cfg(feature = "gui")]
    SurfaceCreateAcknowledged,
    #[cfg(feature = "gui")]
    SurfaceConfigureAcknowledged,
    #[cfg(feature = "gui")]
    SurfaceDestroyAcknowledged,
    #[cfg(feature = "gui")]
    WindowDisconnectAcknowledged,
    /// Session disconnect acknowledged; not a separate DESTROY_SURFACE result.
    #[cfg(feature = "gui")]
    SurfaceDisconnectAcknowledged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observation {
    pub id: ResourceId,
    pub kind: Kind,
    /// A locally observed successful construction, not transitive authority.
    pub derived_from: Option<ResourceId>,
    pub ownership: Ownership,
    pub outcome: Outcome,
}

/// Point-in-time local metadata. It is not a census of native resources.
#[derive(Debug)]
pub struct Snapshot {
    pub observations: Vec<Observation>,
    /// Owner registrations omitted due to capacity/ID exhaustion.
    pub missed: u64,
    /// Retired metadata explicitly discarded, never resources closed by graph.
    pub discarded: u64,
}

struct State {
    entries: Vec<Observation>,
    next: u64,
    missed: u64,
    discarded: u64,
    #[cfg(feature = "gui")]
    lost_surface_events: u64,
}

/// A bounded, explicitly thread-local observer. Normal SDK owners retain their
/// existing auto-traits; these opt-in wrappers borrow this local graph and must
/// stay on its thread. No graph borrow is held across native calls/destructors.
pub struct Graph {
    session: u64,
    limit: usize,
    state: RefCell<State>,
    _local: PhantomData<Rc<()>>,
}

impl Graph {
    /// Reserve metadata once, before observing owners. Zero is a valid disabled
    /// observer. No allocations occur when registering/updating observations.
    pub fn try_new(limit: usize) -> Result<Self> {
        if limit > MAX_OBSERVATIONS {
            return Err(Error(libdunit::EINVAL));
        }
        let mut entries = Vec::new();
        entries.try_reserve_exact(limit).map_err(|_| Error(libdunit::ENOMEM))?;
        let mut session = NEXT_SESSION.load(Ordering::Relaxed);
        loop {
            let next = session.checked_add(1).ok_or(Error(libdunit::ENOBUFS))?;
            match NEXT_SESSION.compare_exchange_weak(session, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break,
                Err(actual) => session = actual,
            }
        }
        Ok(Self {
            session,
            limit,
            state: RefCell::new(State {
                entries, next: 1, missed: 0, discarded: 0,
                #[cfg(feature = "gui")]
                lost_surface_events: 0,
            }),
            _local: PhantomData,
        })
    }

    /// Snapshot metadata only. An allocation failure doesn't affect owners.
    pub fn snapshot(&self) -> Result<Snapshot> {
        let state = self.state.borrow();
        let mut observations = Vec::new();
        observations.try_reserve_exact(state.entries.len()).map_err(|_| Error(libdunit::ENOMEM))?;
        observations.extend_from_slice(&state.entries);
        Ok(Snapshot { observations, missed: state.missed, discarded: state.discarded })
    }

    /// Remove only retired metadata. A live wrapper cannot be removed by ID.
    /// Future registrations never reuse this ID; edges may refer to a discarded
    /// observation. No syscall, close, kill or reap is attempted.
    pub fn discard_retired(&self, id: ResourceId) -> bool {
        let mut state = self.state.borrow_mut();
        let Some(index) = state.entries.iter().position(|entry| entry.id == id && entry.ownership != Ownership::Held) else {
            return false;
        };
        state.entries.remove(index);
        state.discarded = state.discarded.saturating_add(1);
        true
    }

    fn register(&self, kind: Kind, derived_from: Option<ResourceId>) -> Option<ResourceId> {
        let mut state = self.state.borrow_mut();
        let Some(next) = state.next.checked_add(1).filter(|_| state.entries.len() < self.limit) else {
            state.missed = state.missed.saturating_add(1);
            return None;
        };
        let id = ResourceId { session: self.session, sequence: state.next };
        state.next = next;
        state.entries.push(Observation { id, kind, derived_from, ownership: Ownership::Held, outcome: Outcome::Unobserved });
        Some(id)
    }

    fn update(&self, id: Option<ResourceId>, owner: Option<Ownership>, outcome: Option<Outcome>) {
        let Some(id) = id else { return; };
        let mut state = self.state.borrow_mut();
        if let Some(entry) = state.entries.iter_mut().find(|entry| entry.id == id) {
            if let Some(owner) = owner { entry.ownership = owner; }
            if let Some(outcome) = outcome { entry.outcome = outcome; }
        }
    }

    fn track<T>(&self, kind: Kind, derived_from: Option<ResourceId>, value: T) -> Tracked<'_, T> {
        Tracked { graph: self, id: self.register(kind, derived_from), value: Some(value) }
    }

    fn track_result<T>(&self, kind: Kind, derived_from: Option<ResourceId>, result: Result<T>) -> Result<Tracked<'_, T>> {
        result.map(|value| self.track(kind, derived_from, value))
    }

    /// Adopt an already-owned ordinary File without another native operation.
    /// Capacity exhaustion returns a fully usable wrapper with `id()==None`.
    pub fn track_file(&self, value: File) -> TrackedFile<'_> {
        TrackedFile(self.track(Kind::File, None, value))
    }
    pub fn open_file(&self, path: &str) -> Result<TrackedFile<'_>> {
        self.track_result(Kind::File, None, File::open(path)).map(TrackedFile)
    }
    pub fn create_file(&self, path: &str) -> Result<TrackedFile<'_>> {
        self.track_result(Kind::File, None, File::create(path)).map(TrackedFile)
    }
    pub fn open_file_with(&self, options: &OpenOptions, path: &str) -> Result<TrackedFile<'_>> {
        self.track_result(Kind::File, None, options.open(path)).map(TrackedFile)
    }
    pub fn track_child(&self, value: Child) -> TrackedChild<'_> {
        TrackedChild(self.track(Kind::Child, None, value))
    }
    pub fn spawn_child(&self, path: &str) -> Result<TrackedChild<'_>> {
        self.track_result(Kind::Child, None, Child::spawn(path)).map(TrackedChild)
    }
    pub fn spawn_child_with_env(&self, path: &str, args: &[&str], env: &[&str]) -> Result<TrackedChild<'_>> {
        self.track_result(Kind::Child, None, Child::spawn_with_env(path, args, env)).map(TrackedChild)
    }
    pub fn track_pty(&self, value: Pty) -> TrackedPty<'_> {
        TrackedPty(self.track(Kind::Pty, None, value))
    }
    pub fn open_pty(&self) -> Result<TrackedPty<'_>> {
        self.track_result(Kind::Pty, None, Pty::open()).map(TrackedPty)
    }
}

// The generic owner is private: no public callback can invent lifecycle facts,
// no DerefMut can silently replace the resource, no ID can recover the owner.
struct Tracked<'g, T> {
    graph: &'g Graph,
    id: Option<ResourceId>,
    value: Option<T>,
}
impl<T> Tracked<'_, T> {
    fn get(&self) -> &T { self.value.as_ref().unwrap() }
    fn get_mut(&mut self) -> &mut T { self.value.as_mut().unwrap() }
    fn into_inner(mut self) -> T {
        let value = self.value.take().unwrap();
        self.graph.update(self.id, Some(Ownership::HandedOff), None);
        value
    }
    fn close(mut self, close: impl FnOnce(T) -> Result<()>) -> Result<()> {
        let result = close(self.value.take().unwrap());
        let outcome = match result {
            Ok(()) => Outcome::CloseConfirmed,
            Err(error) => Outcome::CloseFailed(error),
        };
        self.graph.update(self.id, Some(Ownership::Consumed), Some(outcome));
        result
    }
    fn record_reap(&self, status: ExitStatus) {
        self.graph.update(self.id, None, Some(Outcome::ReapStatusObserved(status)));
    }
    fn observed_reap(&self, result: Result<Option<ExitStatus>>) -> Result<Option<ExitStatus>> {
        if let Ok(Some(status)) = result {
            self.record_reap(status);
        }
        result
    }
}
impl<T> Drop for Tracked<'_, T> {
    fn drop(&mut self) {
        if let Some(value) = self.value.take() {
            // No RefCell borrow during resource cleanup. Child's actual Drop
            // never kills or reaps; a File/Pty destructor remains best effort.
            drop(value);
            self.graph.update(self.id, Some(Ownership::WrapperDropped), None);
        }
    }
}

pub struct TrackedFile<'g>(Tracked<'g, File>);
impl TrackedFile<'_> {
    pub fn id(&self) -> Option<ResourceId> { self.0.id }
    pub fn into_inner(self) -> File { self.0.into_inner() }
    pub fn metadata(&self) -> Result<Metadata> { self.0.get().metadata() }
    pub fn seek(&mut self, from: SeekFrom) -> Result<u64> { self.0.get_mut().seek(from) }
    pub fn sync_all(&self) -> Result<()> { self.0.get().sync_all() }
    pub fn close(self) -> Result<()> { self.0.close(File::close) }
}
impl Read for TrackedFile<'_> {
    fn read(&mut self, output: &mut [u8]) -> Result<usize> { self.0.get_mut().read(output) }
}
impl Write for TrackedFile<'_> {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> { self.0.get_mut().write(bytes) }
}

pub struct TrackedChild<'g>(Tracked<'g, Child>);
impl TrackedChild<'_> {
    pub fn id(&self) -> Option<ResourceId> { self.0.id }
    pub fn process_id(&self) -> u32 { self.0.get().id() }
    pub fn into_inner(self) -> Child { self.0.into_inner() }
    /// Successful request is not an exit or reap acknowledgment.
    pub fn kill(&mut self) -> Result<()> { self.0.get_mut().kill() }
    pub fn try_wait(&mut self) -> Result<Option<ExitStatus>> {
        let result = self.0.get_mut().try_wait();
        self.0.observed_reap(result)
    }
    pub fn wait_timeout(&mut self, duration: Duration) -> Result<Option<ExitStatus>> {
        let result = self.0.get_mut().wait_timeout(duration);
        self.0.observed_reap(result)
    }
    pub fn wait(&mut self) -> Result<ExitStatus> {
        let status = self.0.get_mut().wait()?;
        self.0.record_reap(status);
        Ok(status)
    }
    pub fn terminate_and_wait(&mut self) -> Result<ExitStatus> {
        let status = self.0.get_mut().terminate_and_wait()?;
        self.0.record_reap(status);
        Ok(status)
    }
}

pub struct TrackedPty<'g>(Tracked<'g, Pty>);
impl<'g> TrackedPty<'g> {
    pub fn id(&self) -> Option<ResourceId> { self.0.id }
    pub fn into_inner(self) -> Pty { self.0.into_inner() }
    pub fn spawn(&self, path: &str, args: &[&str], env: &[&str]) -> Result<TrackedChild<'g>> {
        let result = self.0.get().spawn(path, args, env);
        self.0.graph.track_result(Kind::Child, self.0.id, result).map(TrackedChild)
    }
    pub fn close(self) -> Result<()> { self.0.close(Pty::close) }
}
impl Read for TrackedPty<'_> {
    fn read(&mut self, output: &mut [u8]) -> Result<usize> { self.0.get_mut().read(output) }
}
impl Write for TrackedPty<'_> {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> { self.0.get_mut().write(bytes) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;

    struct Witness<'a>(&'a Cell<u32>);
    impl Drop for Witness<'_> {
        fn drop(&mut self) { self.0.set(self.0.get()+1); }
    }
    fn node(graph: &Graph, id: ResourceId) -> Observation {
        graph.snapshot().unwrap().observations.into_iter().find(|entry| entry.id == id).unwrap()
    }

    #[test]
    fn bounded_tracking_keeps_owner_and_never_reuses_ids() {
        let graph=Graph::try_new(1).unwrap();
        let drops=Cell::new(0);
        let first=graph.track(Kind::File,None,Witness(&drops));
        let first_id=first.id.unwrap();
        assert!(!graph.discard_retired(first_id));
        let second=graph.track(Kind::File,None,Witness(&drops));
        assert_eq!(second.id,None);
        assert_eq!(graph.snapshot().unwrap().missed,1);
        drop(second);
        assert_eq!(drops.get(),1);
        drop(first);
        assert_eq!(drops.get(),2);
        assert_eq!(node(&graph,first_id).ownership,Ownership::WrapperDropped);
        assert!(graph.discard_retired(first_id));
        let third=graph.track(Kind::File,None,Witness(&drops));
        assert_ne!(third.id,Some(first_id));
        assert_eq!(graph.snapshot().unwrap().discarded,1);
        assert!(!graph.discard_retired(first_id));
        let other=Graph::try_new(1).unwrap();
        let foreign=other.track(Kind::File,None,());
        assert_ne!(foreign.id,third.id);
        assert!(!other.discard_retired(first_id));
    }

    #[test]
    fn disabled_and_exhausted_observers_preserve_values() {
        let graph = Graph::try_new(0).unwrap();
        let value = graph.track(Kind::File, None, 17);
        assert_eq!(value.id, None);
        assert_eq!(value.into_inner(), 17);
        assert_eq!(graph.snapshot().unwrap().missed, 1);
        assert_eq!(Graph::try_new(MAX_OBSERVATIONS+1).err(), Some(Error(libdunit::EINVAL)));
        let graph = Graph::try_new(1).unwrap();
        graph.state.borrow_mut().next = u64::MAX;
        let value = graph.track(Kind::File, None, 23);
        assert_eq!(value.id, None);
        assert_eq!(value.into_inner(), 23);
        assert_eq!(graph.state.borrow().next, u64::MAX);
    }

    #[test]
    fn failed_creation_does_not_register_and_handoff_keeps_owner() {
        let graph=Graph::try_new(2).unwrap();
        let drops=Cell::new(0);
        let fail: Result<Tracked<'_, Witness<'_>>>=graph.track_result(Kind::File,None,Err(Error(libdunit::ENOENT)));
        assert_eq!(fail.err(),Some(Error(libdunit::ENOENT)));
        let snapshot=graph.snapshot().unwrap();
        assert!(snapshot.observations.is_empty());
        assert_eq!(snapshot.missed,0);
        let tracked=graph.track_result(Kind::File,None,Ok(Witness(&drops))).unwrap();
        let id=tracked.id.unwrap();
        let owner=tracked.into_inner();
        assert_eq!(drops.get(),0);
        assert_eq!(node(&graph,id).ownership,Ownership::HandedOff);
        drop(owner);
        assert_eq!(drops.get(),1);
        assert_eq!(node(&graph,id).outcome,Outcome::Unobserved);
    }

    #[test]
    fn explicit_close_records_actual_result_and_consumes_once() {
        let graph=Graph::try_new(2).unwrap();
        let drops=Cell::new(0);
        for expected in [Ok(()),Err(Error(libdunit::EIO))] {
            let tracked=graph.track(Kind::File,None,Witness(&drops));
            let id=tracked.id.unwrap();
            let actual=tracked.close(|owner| {
                // The observer is not borrowed during cleanup.
                assert_eq!(node(&graph,id).ownership,Ownership::Held);
                drop(owner);
                expected
            });
            assert_eq!(actual,expected);
            let observed=node(&graph,id);
            assert_eq!(observed.ownership,Ownership::Consumed);
            assert_eq!(observed.outcome,match expected { Ok(())=>Outcome::CloseConfirmed,Err(error)=>Outcome::CloseFailed(error) });
        }
        assert_eq!(drops.get(),2);
    }

    #[test]
    fn derived_observation_does_not_own_parent_or_child() {
        let graph=Graph::try_new(2).unwrap();
        let drops=Cell::new(0);
        let parent=graph.track(Kind::Pty,None,Witness(&drops));
        let child=graph.track_result(Kind::Child,parent.id,Ok(Witness(&drops))).unwrap();
        let parent_id=parent.id.unwrap();
        let child_id=child.id.unwrap();
        drop(parent);
        assert_eq!(drops.get(),1);
        assert_eq!(node(&graph,child_id).derived_from,Some(parent_id));
        assert_eq!(node(&graph,child_id).ownership,Ownership::Held);
        assert!(graph.discard_retired(parent_id));
        assert_eq!(node(&graph,child_id).derived_from,Some(parent_id));
        drop(child);
        assert_eq!(node(&graph,child_id).outcome,Outcome::Unobserved);
        assert_eq!(drops.get(),2);
    }
}
