# Opt-in POSIX IPv4 and IPv6 sockets for Dunit musl

Link a static musl program with `-ldunit_posix_sockets` and include
`<dunit/posix-sockets.h>`. The prepared Dunit sysroot includes the archive
and header. The DWM toolchain image installs the archive under `/system/lib`.
The archive supplies standard C socket symbols for programs that opt in.

A client selects a process-local `NET_CONNECT` grant using
`dunit_socket_use_grant(handle)`. The trusted boot catalog and supervisor
issue grants for UDP, TCP, or both. The application keeps the selected grant
open. Passing zero clears the selection for future sockets.

The adapter supports `AF_INET` and `AF_INET6` with blocking and nonblocking
(`SOCK_NONBLOCK`) modes plus optional `SOCK_CLOEXEC`. Socket creation waits up to five seconds for
acknowledgment from netd, so the first `connect` can submit the connection
request. On a nonblocking socket, `connect` returning `EINPROGRESS` completes
through ordinary `poll(POLLOUT)` and `getsockopt(SOL_SOCKET, SO_ERROR)`. On a
blocking socket, `connect`, `send`, `sendto`, `recv`, `recvfrom` and `shutdown`
wait through `poll` until completion or timeout (`SO_SNDTIMEO` / `SO_RCVTIMEO`).
`dunit_socket_set_nonblocking(fd, nonblocking)` switches userspace blocking mode
on an open socket, and `MSG_DONTWAIT` forces nonblocking behavior per call.

TCP `send` and `recv` use the same partial-I/O and EOF behavior as native
read/write (blocking `send` loops until all bytes are accepted or an error/timeout
occurs). TCP supports `shutdown(SHUT_WR)`. UDP `sendto` and `recvfrom`
preserve datagram boundaries, and `MSG_TRUNC` returns the original datagram
length. `getsockopt` supports `SO_ERROR`, `SO_RCVTIMEO`, `SO_SNDTIMEO`,
`SO_TYPE`, `SO_DOMAIN`, `SO_PROTOCOL` and `IPPROTO_TCP` `TCP_NODELAY` (always
enabled; disabling returns `ENOPROTOOPT`); `setsockopt` supports `SO_RCVTIMEO`,
`SO_SNDTIMEO` and enabling `TCP_NODELAY`. `getsockname` and `getpeername` translate native endpoint
records to `sockaddr_in`. POSIX `poll`, `dup`, `fcntl` and `close` operate on
ordinary native descriptors. Revocation wakes pollers and old socket calls
report EPIPE. A terminal asynchronous error stays associated with the
descriptor for its lifetime.

The adapter requires valid mapped C buffers for structures and
datagrams it packs locally. Native operations retain their separately
verified copyout retry contract. `getaddrinfo`, `freeaddrinfo` and
`gai_strerror` support bare numeric literals without a grant and hostname
queries through the existing scoped dual-stack resolver, with standard `EAI_*`
errors on failure or revocation. `bind`, `listen`, `accept` and `accept4` have
authorized IPv4 TCP-listener and bound-UDP coverage (denying ungranted listener
scopes with `EPERM` and ports `< 1024` without low-port scope with `EACCES`).

For IPv6 link-local unicast, a literal such as `fe80::1%2` accepts a nonzero
decimal native interface index of at most 10 digits and stores it in
`sin6_scope_id`. Bare literals still use the default scope. Named interfaces,
zero, overflow, and zone suffixes on other addresses return `EAI_NONAME`
without DNS fallback. Parsing an index does not prove that the interface exists;
the ordinary granted socket still selects the route. To print the exact numeric
endpoint, use the existing musl `getnameinfo` with
`NI_NUMERICHOST | NI_NUMERICSERV | NI_NUMERICSCOPE`.

The adapter does not implement `AI_V4MAPPED`, `AI_ALL`, or `AI_ADDRCONFIG`
semantics, despite accepting those flags for existing callers. The numeric
round-trip adds no reverse DNS support, interface discovery, or socket rights.

An authorized forward hostname lookup uses one 15-second monotonic deadline
from before opening the DNS descriptor through receipt of its response.
Opening has a five-second cap **within** that interval. Readiness or partial
progress does not reset either deadline. Expiry or a resolver timeout returns
`EAI_AGAIN`; unknown names remain `EAI_NONAME`, and loss or denial of the
service remains `EAI_FAIL`. The adapter does not start a second lookup or
fall back to another resolver; netd's existing retries are unchanged.
The deadline governs which results are accepted, not exact wall time spent
in the scheduler or closing the descriptor. Numeric lookups still bypass
the service entirely.

The C fixture uses the existing E1000 wire peer and the stock netd service.
It checks ungranted creation, process isolation, a mixed pipe/socket poll,
UDP truncation, TCP nonblocking connect, partial I/O, EOF and bridge
withdrawal. See [native verification](../verification/posix-sockets-2026-11-19.json).
The [dual-NIC developer fixture](../../tools/net_ipv6_markers.json) also requires
numeric scope round-trip and link-local UDP echo on the specified second NIC,
alongside the existing IPv6 DNS and ordinary TCP/UDP checks. This is not a
stock-profile grant or Internet test.

The opt-in archive can coexist with musl's existing private AF_UNIX sequenced
packet pairs in the same process. It distinguishes actual native descriptor
types using the existing `LocalPacketOp` query, reuses the pinned musl private
packet metadata implementation and uses typed local packet I/O. It does not
change socketpair creation, local packet framing, descriptor inheritance or
network authority. Generic ancillary transfer remains unsupported. Ordinary
IPv4/IPv6 creation without an explicit selected grant remains denied. Network
`sendmsg` and `recvmsg` gather/scatter at the existing opt-in scalar bridge. A send accepts at most 1024 mapped vectors totaling 65536
bytes. A TCP send above this aggregate bound returns EMSGSIZE, rather than
claiming unrestricted writev support. UDP retains its native single-datagram
bound and reports oversize without splitting. TCP reports actual partial bytes. Receives copy at most
the native payload cap and preserve actual UDP source/length/truncation;
`MSG_TRUNC` returns the original UDP length. Supported send flags are
`MSG_DONTWAIT` and `MSG_NOSIGNAL`; receive flags are `MSG_DONTWAIT`,
`MSG_TRUNC` for UDP and `MSG_CMSG_CLOEXEC` (no ancillary descriptors returned).
Unsupported flags and outgoing ancillary data fail explicitly. Local private
packet vectors are still the exact musl helper and its separate bounds. The
existing authorized Ethernet regression includes actual vector payload,
truncation, partial stream data, EOF, and refusal checks; this does not
establish full libsoup or WebKit Internet compatibility.

`tools/ensure_posix_sockets.py` consumes the private local packet helper from
the pinned musl checkout directly; the output's developer-SDK
`.dunit-posix-sockets-source.json` records exact source, SDK and archive hashes.
The archive is rebuilt on every invocation. Rebuild the musl SDK from the
pinned submodule before building this archive; a source receipt is not a
standalone compatibility or network qualification claim.

The Full developer `net_socket_coexistence` C fixture checks actual private
metadata, packet boundaries, EOF, and both ungranted IP families. It does not
add a boot service or grant. Use `tools/net_socket_coexistence_markers.json`
with the official QEMU development Full terminal harness. The separate
`net_socket_posix_markers.json` still checks authorized ordinary UDP/TCP.

See [native coexistence and scalar regression evidence](../verification/posix-socket-coexistence-2026-12-31.json).

See [native vector network regression evidence](../verification/posix-socket-vectors-2026-12-31.json).
