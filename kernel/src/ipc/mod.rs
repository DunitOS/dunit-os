use crate::process::ProcessId;
use crate::sync::SpinLock;
#[cfg(not(all(feature = "boot-smoke-tests", target_os = "none")))]
use crate::sync::SpinLockGuard;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

pub const MAX_MESSAGE_SIZE: usize = 256;
pub const MAX_QUEUE_MESSAGES: usize = 128;
const SHARD_COUNT: usize = 16;

#[derive(Debug, Clone, Copy)]
pub enum MessageType {
    MouseEvent { x: i32, y: i32, buttons: u8 },
    KeyboardEvent { scancode: u8, pressed: bool },
    RenderFrame { buffer_id: u64 },
    WindowCreate { width: u32, height: u32 },
    WindowClose { window_id: u32 },
}

#[derive(Clone)]
pub struct TransferredFd {
    pub target: crate::process::FdTarget,
    pub status: alloc::sync::Arc<core::sync::atomic::AtomicU32>,
    pub terminal: Option<alloc::sync::Arc<crate::pty::Endpoint>>,
}

pub fn release_transferred_fds(fds: Vec<TransferredFd>) {
    for item in fds {
        match item.target {
            crate::process::FdTarget::Vfs(vfs_fd) => {
                let _ = crate::fs::vfs::close_fd(vfs_fd);
            }
            crate::process::FdTarget::Pipe { id, write } => {
                if crate::pipe::release(id, write) {
                    crate::process::wake_pipe_waiters(id);
                }
            }
            _ => {}
        }
        drop(item.terminal);
    }
}

#[derive(Clone)]
pub struct Message {
    sequence: u64,
    #[cfg(feature = "boot-smoke-tests")]
    queued_at: u64,
    pub sender: ProcessId,
    pub attachment: u32,
    pub fd_attachments: Vec<TransferredFd>,
    pub msg_type: MessageType,
    pub len: usize,
    pub data: [u8; MAX_MESSAGE_SIZE],
}

impl Message {
    pub fn new(sender: ProcessId, msg_type: MessageType) -> Self {
        Self {
            sequence: 0,
            #[cfg(feature = "boot-smoke-tests")]
            queued_at: 0,
            sender,
            attachment: 0,
            fd_attachments: Vec::new(),
            msg_type,
            len: 0,
            data: [0; MAX_MESSAGE_SIZE],
        }
    }

    pub fn with_data(sender: ProcessId, msg_type: MessageType, data: &[u8]) -> Self {
        let mut msg = Self::new(sender, msg_type);
        let len = data.len().min(MAX_MESSAGE_SIZE);
        msg.data[..len].copy_from_slice(&data[..len]);
        msg.len = len;
        msg
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcError {
    InvalidTarget,
    MessageTooLarge,
    QueueFull,
    NoMessage,
    Unavailable,
    AttachmentRequired,
}

pub(crate) struct InboxShard {
    message_queues: BTreeMap<ProcessId, VecDeque<Message>>,
    next_message_sequence: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct IpcStats {
    pub queue_count: u64,
    pub queued_messages: u64,
    pub shared_regions: u64,
    pub max_queue_messages: u64,
}

impl InboxShard {
    const fn new() -> Self {
        Self {
            message_queues: BTreeMap::new(),
            next_message_sequence: 0,
        }
    }

    fn send_message(&mut self, target: ProcessId, mut msg: Message) -> Result<(), IpcError> {
        if !crate::process::process_exists(target) {
            return Err(IpcError::InvalidTarget);
        }
        let queue = self
            .message_queues
            .entry(target)
            .or_insert_with(VecDeque::new);
        if queue.len() >= MAX_QUEUE_MESSAGES {
            #[cfg(feature = "boot-smoke-tests")]
            crate::process::pipeline_profile::IPC.dropped();
            return Err(IpcError::QueueFull);
        }
        self.next_message_sequence = self
            .next_message_sequence
            .checked_add(SHARD_COUNT as u64)
            .expect("IPC sequence exhausted");
        // Each shard owns a distinct residue class. A reservation from a
        // different shard cannot match this queue head.
        msg.sequence = self.next_message_sequence + shard_index(target) as u64;
        #[cfg(feature = "boot-smoke-tests")]
        {
            msg.queued_at = crate::process::pipeline_profile::IPC.pushed(queue.len() + 1);
        }
        queue.push_back(msg);
        Ok(())
    }

    fn has_messages(&self, pid: ProcessId) -> bool {
        self.message_queues
            .get(&pid)
            .map(|q| !q.is_empty())
            .unwrap_or(false)
    }

    fn clear_messages(&mut self, pid: ProcessId) -> Option<VecDeque<Message>> {
        self.message_queues.remove(&pid)
    }
}

fn take_message(queue: &mut VecDeque<Message>) -> Option<Message> {
    let message = queue.pop_front()?;
    #[cfg(feature = "boot-smoke-tests")]
    crate::process::pipeline_profile::IPC.popped(message.queued_at);
    Some(message)
}

// Keep neighboring shards on separate cache lines. All send, receive and
// cleanup operations acquire only the shard for the destination inbox.
#[repr(align(64))]
struct Shard(SpinLock<InboxShard>);
static INBOXES: [Shard; SHARD_COUNT] =
    [const { Shard(SpinLock::new(InboxShard::new())) }; SHARD_COUNT];
static INITIALIZED: AtomicBool = AtomicBool::new(false);

#[cfg(all(feature = "boot-smoke-tests", target_os = "none"))]
pub(crate) mod profile;
#[cfg(all(feature = "boot-smoke-tests", target_os = "none"))]
type InboxGuard = profile::Guard<'static, InboxShard>;
#[cfg(not(all(feature = "boot-smoke-tests", target_os = "none")))]
type InboxGuard = SpinLockGuard<'static, InboxShard>;

fn shard_index(pid: ProcessId) -> usize {
    (pid.0 % SHARD_COUNT as u64) as usize
}

/// Initialize IPC and report the empty inboxes. Queues are created on send.
pub fn init() -> IpcStats {
    assert!(!INITIALIZED.swap(true, Ordering::AcqRel), "IPC initialized twice");
    let stats = ipc_stats();
    crate::memory::serial_write(
        "[IPC] manager ready: bounded byte message queues (lazy per-PID)\r\n",
    );
    stats
}

fn lock_shard(index: usize) -> InboxGuard {
    let lock = &INBOXES[index].0;
    #[cfg(all(feature = "boot-smoke-tests", target_os = "none"))]
    let guard = profile::lock(lock, profile::Kind::Inbox);
    #[cfg(not(all(feature = "boot-smoke-tests", target_os = "none")))]
    let guard = lock.lock();
    guard
}

pub(crate) fn inbox(pid: ProcessId) -> Option<InboxGuard> {
    INITIALIZED.load(Ordering::Acquire).then(|| lock_shard(shard_index(pid)))
}

pub fn has_messages(pid: ProcessId) -> bool {
    inbox(pid).is_some_and(|shard| shard.has_messages(pid))
}

pub fn send_bytes(sender: ProcessId, target: ProcessId, data: &[u8]) -> Result<(), IpcError> {
    if data.is_empty() || data.len() > MAX_MESSAGE_SIZE {
        return Err(IpcError::MessageTooLarge);
    }
    // The target scope closes kill/admission races. The queue lock additionally
    // orders process_exists with registry removal -> mailbox clearing.
    crate::process::with_process_mut(target, |process| {
        if matches!(
            process.state,
            crate::process::ProcessState::Dead | crate::process::ProcessState::Reaped
        ) {
            return Ok(Err(IpcError::InvalidTarget));
        }
        let result = inbox(target)
            .ok_or(IpcError::Unavailable)
            .and_then(|mut manager| {
                manager.send_message(
                    target,
                    Message::with_data(sender, MessageType::WindowClose { window_id: 0 }, data),
                )
            });
        Ok(result)
    })
    .map_err(|_| IpcError::InvalidTarget)??;
    // No task or IPC guard may span a readiness callback.
    crate::process::wake_ipc_waiters(target);
    Ok(())
}

pub fn recv_bytes(pid: ProcessId, out: &mut [u8]) -> Result<usize, IpcError> {
    recv_bytes_with_sender(pid, out).map(|(_, len)| len)
}

pub fn recv_bytes_with_sender(
    pid: ProcessId,
    out: &mut [u8],
) -> Result<(ProcessId, usize), IpcError> {
    let mut manager = inbox(pid).ok_or(IpcError::Unavailable)?;
    let queue = manager
        .message_queues
        .get_mut(&pid)
        .ok_or(IpcError::NoMessage)?;
    if queue.is_empty() {
        return Err(IpcError::NoMessage);
    }
    if queue[0].attachment != 0 || !queue[0].fd_attachments.is_empty() {
        return Err(IpcError::AttachmentRequired);
    }
    let len = queue[0].len;
    if out.len() < len {
        return Err(IpcError::MessageTooLarge);
    }
    let message = take_message(queue).expect("checked nonempty queue");
    out[..len].copy_from_slice(&message.data[..len]);
    Ok((message.sender, len))
}

pub fn ipc_stats() -> IpcStats {
    if !INITIALIZED.load(Ordering::Acquire) {
        return IpcStats::default();
    }
    // The diagnostic snapshot acquires shards in index order. The data path
    // never holds two inbox locks simultaneously.
    let shards: [InboxGuard; SHARD_COUNT] = core::array::from_fn(lock_shard);
    IpcStats {
        queue_count: shards.iter().map(|shard| shard.message_queues.len() as u64).sum(),
        queued_messages: shards
            .iter()
            .flat_map(|shard| shard.message_queues.values())
            .map(|queue| queue.len() as u64)
            .sum(),
        // The legacy stats field counted the unused IPC allocator. Live shared
        // frame objects are owned by the VM registry.
        shared_regions: 0,
        max_queue_messages: MAX_QUEUE_MESSAGES as u64,
    }
}

/// Authenticated attachment metadata is supplied only by the atomic handle syscall.
pub fn send_attached(
    sender: ProcessId,
    target: &mut crate::process::Process,
    data: &[u8],
    attachment: u32,
) -> Result<(), IpcError> {
    if data.is_empty() || data.len() > MAX_MESSAGE_SIZE {
        return Err(IpcError::MessageTooLarge);
    }
    let mut message = Message::with_data(sender, MessageType::WindowClose { window_id: 0 }, data);
    message.attachment = attachment;
    if matches!(
        target.state,
        crate::process::ProcessState::Dead | crate::process::ProcessState::Reaped
    ) {
        return Err(IpcError::InvalidTarget);
    }
    inbox(target.pid)
        .ok_or(IpcError::Unavailable)?
        .send_message(target.pid, message)?;
    Ok(()) // caller notifies only after releasing the target task transaction
}
pub fn send_fd_attached(
    sender: ProcessId,
    target: &mut crate::process::Process,
    data: &[u8],
    fd_attachments: Vec<TransferredFd>,
) -> Result<(), (IpcError, Vec<TransferredFd>)> {
    if data.is_empty() || data.len() > MAX_MESSAGE_SIZE {
        return Err((IpcError::MessageTooLarge, fd_attachments));
    }
    if matches!(
        target.state,
        crate::process::ProcessState::Dead | crate::process::ProcessState::Reaped
    ) {
        return Err((IpcError::InvalidTarget, fd_attachments));
    }
    let mut manager = match inbox(target.pid) {
        Some(manager) => manager,
        None => return Err((IpcError::Unavailable, fd_attachments)),
    };
    if !crate::process::process_exists(target.pid) {
        return Err((IpcError::InvalidTarget, fd_attachments));
    }
    if manager
        .message_queues
        .get(&target.pid)
        .is_some_and(|q| q.len() >= MAX_QUEUE_MESSAGES)
    {
        return Err((IpcError::QueueFull, fd_attachments));
    }
    let mut message = Message::with_data(sender, MessageType::WindowClose { window_id: 0 }, data);
    message.fd_attachments = fd_attachments;
    let _ = manager.send_message(target.pid, message);
    Ok(())
}

pub fn clear_messages_for_process(pid: ProcessId) {
    let drained = inbox(pid).and_then(|mut shard| shard.clear_messages(pid));
    if let Some(queue) = drained {
        for msg in queue {
            if !msg.fd_attachments.is_empty() {
                release_transferred_fds(msg.fd_attachments);
            }
        }
    }
}

pub fn peek_attached(pid: ProcessId) -> Result<Message, IpcError> {
    inbox(pid)
        .ok_or(IpcError::Unavailable)?
        .message_queues
        .get(&pid)
        .and_then(|q| q.front())
        .cloned()
        .ok_or(IpcError::NoMessage)
}
#[cfg(feature = "boot-smoke-tests")]
fn consume_attached(pid: ProcessId, packet: &Message) -> Result<(), IpcError> {
    commit_attached(pid, packet, || Ok::<(), core::convert::Infallible>(())).map(|_| ())
}

/// Publish prevalidated output only for the same packet still at the head.
/// The publisher may mutate already locked task state, but must not take any
/// task, mapping or backend lock. On rejection, the queue retains the packet.
pub(crate) fn commit_attached<E>(
    pid: ProcessId,
    packet: &Message,
    publish: impl FnOnce() -> Result<(), E>,
) -> Result<Result<Message, E>, IpcError> {
    let mut manager = inbox(pid).ok_or(IpcError::Unavailable)?;
    let queue = manager
        .message_queues
        .get_mut(&pid)
        .ok_or(IpcError::NoMessage)?;
    if queue
        .front()
        .is_none_or(|front| front.sequence != packet.sequence)
    {
        return Err(IpcError::NoMessage);
    }
    Ok(publish().map(|()| take_message(queue).expect("verified IPC head")))
}

#[cfg(feature = "boot-smoke-tests")]
mod smoke;
#[cfg(feature = "boot-smoke-tests")]
pub use smoke::run_ipc_lock_smoke;
