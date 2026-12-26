//! Real native SDK network owners against the isolated local QEMU Ethernet peer.
//! No external server or new grants; init supplies the existing scoped grant.
#![no_std]
#![no_main]
use dunit::{
    env, errno,
    io::{Read, Write},
    net::{Ipv4Addr, NetGrant, SocketAddrV4},
    resources::{Graph, Kind, Observation, Outcome, Ownership, ResourceId, TrackedNetGrant, TrackedUdpSocket},
    time::{self, Duration, Instant},
    Error, Result,
};
use libdunit::{self as sys, wait_set};

const HOST: [u8; 4] = [192, 0, 2, 1];
const GUEST: [u8; 4] = [192, 0, 2, 12];
const UDP_PORT: u16 = 5433;
const TCP_PORT: u16 = 5432;
const UDP_REQUEST: &[u8] = b"fixture-udp-request-v1";
const UDP_REPLY: &[u8] = b"fixture-udp-truncated-v1";
const TCP_LENGTH: usize = 5000;
const TCP_REPLY: &[u8] = b"fixture-tcp-partial-read-and-EOF";
const TIMEOUT: Duration = Duration::from_secs(30);

fn find(graph: &Graph, id: ResourceId) -> Result<Observation> {
    graph.snapshot()?.observations.into_iter().find(|entry| entry.id == id).ok_or(Error(errno::EIO))
}
fn checked(value: isize) -> Result<usize> {
    if value < 0 { Err(Error(value)) } else { Ok(value as usize) }
}
fn left(start: Instant) -> Result<Duration> {
    let duration = TIMEOUT.checked_sub(start.elapsed()?).unwrap_or_default();
    if duration.is_zero() { return Err(Error(errno::EAGAIN)); }
    Ok(duration)
}

// Normal existing init grant delivery: exact authenticated supervisor and
// private descriptor table, not a graph raw-adopt API.
fn receive_grant() -> Result<u32> {
    let start = Instant::now()?;
    let supervisor = env::var("DUNIT_NET_SUPERVISOR")?
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|pid| *pid != 0).ok_or(Error(errno::EACCES))?;
    let mut payload = [0; 256];
    loop {
        let mut sender = 0;
        let mut attachment = 0;
        let got = sys::ipc_recv_handle(&mut payload, &mut sender, &mut attachment);
        if got == errno::EAGAIN {
            wait_set::wait(&[wait_set::Interest::ipc(0)], &mut [wait_set::Event::default()],
                           left(start)?.as_nanos() as u64).map_err(Error)?;
            continue;
        }
        let length = checked(got)?;
        if attachment != 0 { let _ = sys::handle_close(attachment); }
        if sender == supervisor && attachment == 0 && length == 4 {
            let raw = u32::from_le_bytes(payload[..4].try_into().unwrap());
            if raw != 0 { return Ok(raw); }
        }
        left(start)?;
    }
}

// The current SDK does not expose a system socket census. This checks an
// actual locally allocated lowest-free native descriptor slot, then releases
// our own probe. No raw number is used to close a graph-owned socket.
fn vacant_slot() -> Result<u32> {
    let fd = checked(sys::open("/dev/null", sys::OPEN_READ))?;
    checked(sys::close(fd))?;
    u32::try_from(fd).map_err(|_| Error(errno::EIO))
}
fn open_udp<'g>(grant: &TrackedNetGrant<'g>) -> Result<TrackedUdpSocket<'g>> {
    let start = Instant::now()?;
    loop {
        match grant.open_udp() {
            Ok(socket) => return Ok(socket),
            Err(Error(err)) if matches!(err, errno::EAGAIN | errno::ENOENT | errno::EPIPE | errno::ENFILE) => {
                time::sleep(left(start)?.min(Duration::from_millis(20)))?;
            }
            Err(error) => return Err(error),
        }
    }
}

#[dunit::main]
fn main() -> Result<()> {
    let raw = receive_grant()?;
    let graph = Graph::try_new(4)?;
    let grant = graph.track_net_grant(NetGrant::from_raw_handle(raw)?);
    let grant_id = grant.id().ok_or(Error(errno::EIO))?;
    assert_eq!(find(&graph, grant_id)?.kind, Kind::NetGrant);
    let slot = vacant_slot()?;
    assert!(slot >= 3);

    let remote_udp = SocketAddrV4::new(Ipv4Addr::from(HOST), UDP_PORT);
    let mut udp = open_udp(&grant)?;
    let uid = udp.id().ok_or(Error(errno::EIO))?;
    assert_eq!(udp.descriptor(), slot);
    assert_eq!(find(&graph, uid)?.derived_from, Some(grant_id));
    assert_eq!(find(&graph, uid)?.outcome, Outcome::UdpOpenAcknowledged);
    udp.set_read_timeout(Some(TIMEOUT))?;
    udp.set_write_timeout(Some(TIMEOUT))?;
    udp.connect(remote_udp)?;
    assert_eq!(find(&graph, uid)?.outcome, Outcome::UdpPeerConfigured);
    assert_eq!(udp.peer_addr()?, Some(remote_udp));
    // Ordinary size validation, not a network fault/security probe.
    assert_eq!(udp.send(&[0; 1473]), Err(Error(errno::EMSGSIZE)));
    assert_eq!(find(&graph, uid)?.outcome, Outcome::SocketOperationFailed(Error(errno::EMSGSIZE)));
    assert_eq!(find(&graph, uid)?.ownership, Ownership::Held);
    assert_eq!(udp.send(UDP_REQUEST)?, UDP_REQUEST.len());
    let mut datagram = [0; 64];
    let (copied, full, addr) = udp.recv_from_full(&mut datagram)?;
    assert_eq!(addr, remote_udp);
    assert_eq!(copied, UDP_REPLY.len());
    assert_eq!(full, UDP_REPLY.len());
    assert_eq!(&datagram[..copied], UDP_REPLY);
    udp.close()?;
    assert_eq!(find(&graph, uid)?.ownership, Ownership::Consumed);
    assert_eq!(find(&graph, uid)?.outcome, Outcome::CloseConfirmed);
    assert_eq!(vacant_slot()?, slot);
    dunit::println!("[GRAPHNET] normal UDP bytes, local error, consuming close and native slot restored")?;

    // More than the current 16 bridge slots, and more than the per-owner 8.
    // Every successful actual open waits for netd; explicit close is followed
    // by native slot reuse. Graph capacity intentionally becomes exhausted.
    const CYCLES: usize = 20;
    for _ in 0..CYCLES {
        let socket = open_udp(&grant)?;
        let id = socket.id();
        assert_eq!(socket.descriptor(), slot);
        socket.close()?;
        if let Some(id) = id { assert_eq!(find(&graph, id)?.outcome, Outcome::CloseConfirmed); }
        assert_eq!(vacant_slot()?, slot);
    }
    let bounded = graph.snapshot()?;
    assert_eq!(bounded.observations.len(), 4);
    assert_eq!(bounded.missed, (CYCLES-2) as u64);
    for entry in bounded.observations {
        if entry.ownership != Ownership::Held { assert!(graph.discard_retired(entry.id)); }
    }
    assert_eq!(graph.snapshot()?.observations.len(), 1);
    dunit::println!("[GRAPHNET] 20 real socket open/close cycles, slot reused, bounded graph omitted only metadata")?;

    let remote_tcp = SocketAddrV4::new(Ipv4Addr::from(HOST), TCP_PORT);
    let before = graph.snapshot()?;
    assert_eq!(grant.connect_tcp_timeout(remote_tcp, Duration::ZERO).err(), Some(Error(errno::EINVAL)));
    let after = graph.snapshot()?;
    assert_eq!(before.observations, after.observations);
    assert_eq!(before.missed, after.missed);
    let mut tcp = grant.connect_tcp_timeout(remote_tcp, TIMEOUT)?;
    let tid = tcp.id().ok_or(Error(errno::EIO))?;
    assert_eq!(tcp.descriptor(), slot);
    assert_eq!(find(&graph, tid)?.derived_from, Some(grant_id));
    assert_eq!(find(&graph, tid)?.outcome, Outcome::TcpConnectAcknowledged);
    assert_eq!(tcp.peer_addr()?, remote_tcp);
    assert_eq!(tcp.local_addr()?.ip(), Ipv4Addr::from(GUEST));
    tcp.set_read_timeout(Some(TIMEOUT))?;
    tcp.set_write_timeout(Some(TIMEOUT))?;
    assert_eq!(tcp.read(&mut [])?, 0);
    assert_eq!(find(&graph, tid)?.outcome, Outcome::TcpConnectAcknowledged);
    grant.close()?;
    assert_eq!(find(&graph, grant_id)?.outcome, Outcome::CloseConfirmed);
    assert_eq!(find(&graph, tid)?.ownership, Ownership::Held);
    // The test observes retirement of its own just-consumed handle via the
    // existing rights query. No reuse/duplicate/adoption or scope change.
    assert_eq!(sys::handle_rights(raw), errno::EBADF);

    let mut request = [0; TCP_LENGTH];
    for (i, byte) in request.iter_mut().enumerate() { *byte = (i % 251) as u8; }
    tcp.write_all(&request)?;
    let mut total = 0;
    let mut chunk = [0; 7];
    loop {
        let n = tcp.read(&mut chunk)?;
        if n == 0 { break; }
        assert!(total+n <= TCP_REPLY.len());
        assert_eq!(&chunk[..n], &TCP_REPLY[total..total+n]);
        total += n;
    }
    assert_eq!(total, TCP_REPLY.len());
    assert_eq!(find(&graph, tid)?.outcome, Outcome::TcpReadEofObserved);
    assert_eq!(find(&graph, tid)?.ownership, Ownership::Held);
    tcp.shutdown_write()?;
    assert_eq!(find(&graph, tid)?.outcome, Outcome::TcpWriteShutdownAcknowledged);
    tcp.close()?;
    assert_eq!(find(&graph, tid)?.outcome, Outcome::CloseConfirmed);
    assert_eq!(find(&graph, tid)?.ownership, Ownership::Consumed);
    assert_eq!(vacant_slot()?, slot);
    let snapshot = graph.snapshot()?;
    assert_eq!(snapshot.observations.len(), 2);
    assert!(snapshot.observations.iter().all(|entry| entry.ownership == Ownership::Consumed));
    dunit::println!("[GRAPHNET] actual TCP bytes and EOF, grant independent retirement, write shutdown and local close; no held observations")?;
    Ok(())
}
