//! Opt-in network owners over the existing native SDK and netd transport.
//! No grant creation/adoption from raw numbers, no new network policy.
use super::{Graph, Kind, Outcome, ResourceId, Tracked};
use crate::{
    io::{Read, Write},
    net::{NetGrant, SocketAddr, SocketAddrV4, TcpStream, UdpSocket},
    time::Duration,
    Error, Result,
};

impl Graph {
    /// Accept an already-owned, checked native grant; this does not create,
    /// duplicate, transfer or widen the capability.
    pub fn track_net_grant(&self, value: NetGrant) -> TrackedNetGrant<'_> {
        TrackedNetGrant(self.track(Kind::NetGrant, None, value))
    }
    /// Track an existing stream without claiming a fresh connect/accept event.
    pub fn track_tcp_stream(&self, value: TcpStream) -> TrackedTcpStream<'_> {
        TrackedTcpStream(self.track(Kind::TcpStream, None, value))
    }
    pub fn track_udp_socket(&self, value: UdpSocket) -> TrackedUdpSocket<'_> {
        TrackedUdpSocket(self.track(Kind::UdpSocket, None, value))
    }
}

/// The borrowed grant can construct derived socket owners. Closing it is only
/// local grant retirement, not a graph cascade or a promise to revoke sockets.
pub struct TrackedNetGrant<'g>(Tracked<'g, NetGrant>);
impl<'g> TrackedNetGrant<'g> {
    pub fn id(&self) -> Option<ResourceId> { self.0.id }
    pub fn into_inner(self) -> NetGrant { self.0.into_inner() }
    pub fn close(self) -> Result<()> { self.0.close(NetGrant::close) }

    fn tcp_result(&self, result: Result<TcpStream>) -> Result<TrackedTcpStream<'g>> {
        let socket = self.0.graph.track_result(Kind::TcpStream, self.0.id, result)?;
        socket.graph.update(socket.id, None, Some(Outcome::TcpConnectAcknowledged));
        Ok(TrackedTcpStream(socket))
    }
    pub fn connect_tcp(&self, addr: impl Into<SocketAddr>) -> Result<TrackedTcpStream<'g>> {
        self.tcp_result(TcpStream::connect(self.0.get(), addr))
    }
    pub fn connect_tcp_timeout(&self, addr: impl Into<SocketAddr>, timeout: Duration) -> Result<TrackedTcpStream<'g>> {
        self.tcp_result(TcpStream::connect_timeout(self.0.get(), addr, timeout))
    }
    pub fn connect_tcp_host(&self, host: &str, port: u16) -> Result<TrackedTcpStream<'g>> {
        self.tcp_result(TcpStream::connect_host(self.0.get(), host, port))
    }
    pub fn connect_tcp_host_timeout(&self, host: &str, port: u16, timeout: Duration) -> Result<TrackedTcpStream<'g>> {
        self.tcp_result(TcpStream::connect_host_timeout(self.0.get(), host, port, timeout))
    }
    fn udp_result(&self, result: Result<UdpSocket>) -> Result<TrackedUdpSocket<'g>> {
        let socket = self.0.graph.track_result(Kind::UdpSocket, self.0.id, result)?;
        socket.graph.update(socket.id, None, Some(Outcome::UdpOpenAcknowledged));
        Ok(TrackedUdpSocket(socket))
    }
    pub fn open_udp(&self) -> Result<TrackedUdpSocket<'g>> {
        self.udp_result(UdpSocket::open(self.0.get()))
    }
    pub fn bind_udp(&self, addr: impl Into<SocketAddr>) -> Result<TrackedUdpSocket<'g>> {
        self.udp_result(UdpSocket::bind(self.0.get(), addr))
    }
}

impl<T> Tracked<'_, T> {
    fn socket_result<R>(&self, result: Result<R>) -> Result<R> {
        // EAGAIN from nonblocking flow control is still an observed native
        // result, not an assertion that the connection is dead.
        if let Err(error) = &result {
            self.graph.update(self.id, None, Some(Outcome::SocketOperationFailed(*error)));
        }
        result
    }
    fn socket_status(&self, result: Result<Option<Error>>) -> Result<Option<Error>> {
        if let Ok(Some(error)) = result {
            self.graph.update(self.id, None, Some(Outcome::SocketErrorObserved(error)));
        }
        self.socket_result(result)
    }
    fn tcp_read_result(&self, length: usize, result: Result<usize>) -> Result<usize> {
        if length != 0 && result == Ok(0) {
            self.graph.update(self.id, None, Some(Outcome::TcpReadEofObserved));
        }
        self.socket_result(result)
    }
    fn socket_ack(&self, result: Result<()>, outcome: Outcome) -> Result<()> {
        if result.is_ok() {
            self.graph.update(self.id, None, Some(outcome));
        }
        self.socket_result(result)
    }
}

pub struct TrackedTcpStream<'g>(Tracked<'g, TcpStream>);
impl TrackedTcpStream<'_> {
    pub fn id(&self) -> Option<ResourceId> { self.0.id }
    pub fn into_inner(self) -> TcpStream { self.0.into_inner() }
    pub fn close(self) -> Result<()> { self.0.close(TcpStream::close) }
    /// Existing descriptor number for borrowed readiness interests, not the
    /// graph ID or authority to adopt/close it separately.
    pub fn descriptor(&self) -> u32 { self.0.get().descriptor() }
    pub fn local_socket_addr(&self) -> Result<SocketAddr> { self.0.socket_result(self.0.get().local_socket_addr()) }
    pub fn peer_socket_addr(&self) -> Result<SocketAddr> { self.0.socket_result(self.0.get().peer_socket_addr()) }
    pub fn local_addr(&self) -> Result<SocketAddrV4> { self.0.socket_result(self.0.get().local_addr()) }
    pub fn peer_addr(&self) -> Result<SocketAddrV4> { self.0.socket_result(self.0.get().peer_addr()) }
    pub fn shutdown_write(&self) -> Result<()> {
        self.0.socket_ack(self.0.get().shutdown_write(), Outcome::TcpWriteShutdownAcknowledged)
    }
    pub fn set_nonblocking(&mut self, nonblocking: bool) { self.0.get_mut().set_nonblocking(nonblocking); }
    pub fn is_nonblocking(&self) -> bool { self.0.get().is_nonblocking() }
    pub fn set_read_timeout(&mut self, timeout: Option<Duration>) -> Result<()> {
        let result = self.0.get_mut().set_read_timeout(timeout);
        self.0.socket_result(result)
    }
    pub fn read_timeout(&self) -> Option<Duration> { self.0.get().read_timeout() }
    pub fn set_write_timeout(&mut self, timeout: Option<Duration>) -> Result<()> {
        let result = self.0.get_mut().set_write_timeout(timeout);
        self.0.socket_result(result)
    }
    pub fn write_timeout(&self) -> Option<Duration> { self.0.get().write_timeout() }
    pub fn take_error(&self) -> Result<Option<Error>> { self.0.socket_status(self.0.get().take_error()) }
}
impl Read for TrackedTcpStream<'_> {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        let length = out.len();
        let result = self.0.get_mut().read(out);
        self.0.tcp_read_result(length, result)
    }
}
impl Write for TrackedTcpStream<'_> {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        let result = self.0.get_mut().write(bytes);
        self.0.socket_result(result)
    }
}

pub struct TrackedUdpSocket<'g>(Tracked<'g, UdpSocket>);
impl TrackedUdpSocket<'_> {
    pub fn id(&self) -> Option<ResourceId> { self.0.id }
    pub fn into_inner(self) -> UdpSocket { self.0.into_inner() }
    pub fn close(self) -> Result<()> { self.0.close(UdpSocket::close) }
    pub fn descriptor(&self) -> u32 { self.0.get().descriptor() }
    pub fn connect(&self, addr: impl Into<SocketAddr>) -> Result<()> {
        self.0.socket_ack(self.0.get().connect(addr), Outcome::UdpPeerConfigured)
    }
    pub fn send_to(&self, bytes: &[u8], addr: impl Into<SocketAddr>) -> Result<usize> {
        self.0.socket_result(self.0.get().send_to(bytes, addr))
    }
    pub fn send(&self, bytes: &[u8]) -> Result<usize> { self.0.socket_result(self.0.get().send(bytes)) }
    pub fn recv_from_addr_full(&self, out: &mut [u8]) -> Result<(usize, usize, SocketAddr)> {
        self.0.socket_result(self.0.get().recv_from_addr_full(out))
    }
    pub fn recv_from_full(&self, out: &mut [u8]) -> Result<(usize, usize, SocketAddrV4)> {
        self.0.socket_result(self.0.get().recv_from_full(out))
    }
    pub fn recv_from_addr(&self, out: &mut [u8]) -> Result<(usize, SocketAddr)> {
        self.0.socket_result(self.0.get().recv_from_addr(out))
    }
    pub fn recv_from(&self, out: &mut [u8]) -> Result<(usize, SocketAddrV4)> {
        self.0.socket_result(self.0.get().recv_from(out))
    }
    // Zero-length datagrams are data, not TCP EOF.
    pub fn recv(&self, out: &mut [u8]) -> Result<usize> { self.0.socket_result(self.0.get().recv(out)) }
    pub fn local_socket_addr(&self) -> Result<SocketAddr> { self.0.socket_result(self.0.get().local_socket_addr()) }
    pub fn peer_socket_addr(&self) -> Result<Option<SocketAddr>> { self.0.socket_result(self.0.get().peer_socket_addr()) }
    pub fn local_addr(&self) -> Result<SocketAddrV4> { self.0.socket_result(self.0.get().local_addr()) }
    pub fn peer_addr(&self) -> Result<Option<SocketAddrV4>> { self.0.socket_result(self.0.get().peer_addr()) }
    pub fn set_nonblocking(&mut self, nonblocking: bool) { self.0.get_mut().set_nonblocking(nonblocking); }
    pub fn is_nonblocking(&self) -> bool { self.0.get().is_nonblocking() }
    pub fn set_read_timeout(&mut self, timeout: Option<Duration>) -> Result<()> {
        let result = self.0.get_mut().set_read_timeout(timeout);
        self.0.socket_result(result)
    }
    pub fn read_timeout(&self) -> Option<Duration> { self.0.get().read_timeout() }
    pub fn set_write_timeout(&mut self, timeout: Option<Duration>) -> Result<()> {
        let result = self.0.get_mut().set_write_timeout(timeout);
        self.0.socket_result(result)
    }
    pub fn write_timeout(&self) -> Option<Duration> { self.0.get().write_timeout() }
    pub fn take_error(&self) -> Result<Option<Error>> { self.0.socket_status(self.0.get().take_error()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::{Observation, Ownership};

    fn find(graph: &Graph, id: ResourceId) -> Observation {
        graph.snapshot().unwrap().observations.into_iter().find(|entry| entry.id == id).unwrap()
    }

    #[test]
    fn network_outcomes_do_not_retire_or_confuse_zero_length_io() {
        let graph = Graph::try_new(3).unwrap();
        let grant = graph.track(Kind::NetGrant, None, ());
        let tcp = graph.track(Kind::TcpStream, grant.id, ());
        let udp = graph.track(Kind::UdpSocket, grant.id, ());
        let id = tcp.id.unwrap();
        graph.update(tcp.id, None, Some(Outcome::TcpConnectAcknowledged));
        assert_eq!(tcp.tcp_read_result(0, Ok(0)), Ok(0));
        assert_eq!(find(&graph, id).outcome, Outcome::TcpConnectAcknowledged);
        assert_eq!(tcp.tcp_read_result(1, Ok(0)), Ok(0));
        assert_eq!(find(&graph, id).outcome, Outcome::TcpReadEofObserved);
        let error = Error(libdunit::EAGAIN);
        assert_eq!(tcp.socket_ack(Err(error), Outcome::TcpWriteShutdownAcknowledged), Err(error));
        assert_eq!(find(&graph, id).outcome, Outcome::SocketOperationFailed(error));
        assert_eq!(find(&graph, id).ownership, Ownership::Held);
        assert_eq!(tcp.socket_ack(Ok(()), Outcome::TcpWriteShutdownAcknowledged), Ok(()));
        assert_eq!(find(&graph, id).outcome, Outcome::TcpWriteShutdownAcknowledged);
        let udp_id = udp.id.unwrap();
        graph.update(udp.id, None, Some(Outcome::UdpOpenAcknowledged));
        assert_eq!(udp.socket_result(Ok(0usize)), Ok(0));
        assert_eq!(find(&graph, udp_id).outcome, Outcome::UdpOpenAcknowledged);
        assert_eq!(udp.socket_status(Ok(Some(error))), Ok(Some(error)));
        assert_eq!(find(&graph, udp_id).outcome, Outcome::SocketErrorObserved(error));
        let grant_id = grant.id.unwrap();
        assert_eq!(grant.close(|_| Ok(())), Ok(()));
        assert_eq!(find(&graph, grant_id).ownership, Ownership::Consumed);
        assert_eq!(find(&graph, id).ownership, Ownership::Held);
        assert_eq!(find(&graph, udp_id).ownership, Ownership::Held);
    }

    #[test]
    fn failed_network_construction_has_no_local_observation() {
        let graph = Graph::try_new(1).unwrap();
        let grant = graph.track(Kind::NetGrant, None, ());
        let error = Error(libdunit::EINVAL);
        let result: Result<Tracked<'_, ()>> = graph.track_result(Kind::TcpStream, grant.id, Err(error));
        assert_eq!(result.err(), Some(error));
        let snapshot = graph.snapshot().unwrap();
        assert_eq!(snapshot.observations.len(), 1);
        assert_eq!(snapshot.missed, 0);
        let attempted = graph.track_result(Kind::UdpSocket, grant.id, Ok(42)).unwrap();
        assert_eq!(attempted.id, None);
        assert_eq!(attempted.into_inner(), 42);
        assert_eq!(graph.snapshot().unwrap().missed, 1);
    }
}
