# Normal stock-netd multi-MiB traffic and reconnect — 2026-12-26

This closes a narrow N2/N3 normal-traffic gap, not the entire N0/N3 matrix.
The earlier Reno native test transfers 23,360 bytes and the 24-cycle
acceptance soak sends 4-byte `soak` messages. Here, the actual release x86
kernel, stock netd and native init supervise a dedicated private client. The
private boot catalog grants only UDP, TCP and status to that client (35),
without raw packet, listener, low-port, configuration or administrator
rights. No external traffic leaves the QEMU localhost-only Ethernet peer.
No production network policy, public ABI, rights or default image changes;
the new client is not a default release payload.

## Exact normal workload and independent witness

Every lane makes 26 real, separate, clean TCP connections. The first two
transfer 1 MiB *in each direction* over each actual connection, followed by
24 reconnects transferring 64 bytes each way. A fixed-size 4096-byte client
buffer generates and validates all bytes. A new hostname is resolved before
each connection; each name is answered by an actual DNS A transaction on the
wire, and a 128-byte UDP datagram is echoed and checked. After the first long
stream the client sends one ordinary datagram to an intentionally silent peer
port and verifies its native bounded read timeout, then resolves the next
name, exchanges UDP and reconnects successfully. Clean shutdown-write/EOF and
peer FIN/ACK retirement are required for every round. The guest exits code 0.

The peer independently validates Ethernet/IP/TCP/UDP checksum/tuple, exact
payload, cumulative ACK, bounded receive window, framing and close state;
echo bytes use XOR-A5 of verified guest payload. The peer generates data from
round/offset formula rather than trusting a guest-supplied digest. It does
not deliberately drop, corrupt, reorder, scan or send malformed traffic. Its
normal retransmission and receiver-window support is bounded. The peer
records each clean completed round and exact ACKed echoed bytes, wire frame
counts, actual elapsed time and error list. UDP timeout must receive exactly
one valid unanswered datagram. The guest also independently reads native NIC
status before and after the traffic and reports RX/TX packets, bytes, drops
and errors. Success requires exact client payload, independent peer
acceptance, and explicit supervisor clean exit. This is short multi-MiB
normal traffic, not a ten-minute soak, concurrent multi-client test, memory
leak detector or physical network speed benchmark.

## Actual native results

Each lane is QEMU 10.0.13 x86-64 q35, 512 MiB, four vCPUs and TCG, with a
fresh private ISO and localhost-only socket peer. Exact same kernel and
archive for all three lanes. Kernel SHA-256
`7fc5591e82517759f46aa880c9f95fac855e78fece2c341803afe5f0044048ed`,
ISO SHA-256
`039fd7a6b3ea499c66eb6172e7413e4be2a67132666d188c265327820c0d73a4`,
archive SHA-256
`b3b1a6ad6ed3d4892a781cc6eac81d933240995e8b0a2dc86ca9a76001b7c2e0`.
The actual supervisor, stock netd and native client compiled and passed the
strict x86 ELF checker. In the modern-only lanes the serial log confirms the
real modern PCI_CFG VERSION_1 packet driver with 12-byte headers; E1000 uses
its existing INTx path.

All three lanes passed the same strict workload: 2,098,688 guest TCP bytes
and 2,098,688 acknowledged echo bytes, exactly 26 DNS queries for 26 names,
26 valid UDP exchanges, one silent datagram, zero peer errors, 26 clean TCP
closes, and no guest NIC RX drops or TX errors in the measured interval. No
service restart or fault occurred. The initial reference run also completed
the entire peer and guest workload but the harness had guessed a different
supervisor clean-exit literal; the final repeat explicitly requires the
actual `exited cleanly (code 0)` status and passed. No behavioral acceptance
was removed.

| Actual lane | Guest deadline elapsed | Silent UDP timeout | Peer elapsed | Aggregate TCP payload B/s |
|---|---:|---:|---:|---:|
| E1000 BIOS INTx | 4,086 ms | 354 ms | 3.059 s | 1,372,126 |
| Modern VirtIO-net BIOS poll | 13,958 ms | 354 ms | 12.923 s | 324,790 |
| Modern VirtIO-net UEFI poll | 13,685 ms | 358 ms | 12.645 s | 331,933 |

Peer throughput is aggregate sum of both verified payload directions divided
by actual host elapsed from first TCP connection through final close,
including ordinary inter-round DNS/UDP and the deliberate timeout. The guest
elapsed includes its initial DNS/UDP and status queries. E1000 and modern BIOS
were run concurrently in this TCG environment; UEFI separately. Numbers are
actual test measurements, not directly comparable hardware benchmarks.

| Lane | Guest RX frames/bytes | Guest TX frames/bytes | External guest frames/bytes | Peer responses |
|---|---:|---:|---:|---:|
| E1000 BIOS | 4,225 / 2,331,134 | 6,859 / 2,488,768 | 6,863 / 2,489,008 | 4,225 |
| Modern BIOS | 4,225 / 2,331,134 | 5,334 / 2,397,268 | 5,338 / 2,397,508 | 4,225 |
| Modern UEFI | 4,225 / 2,331,134 | 5,340 / 2,397,628 | 5,344 / 2,397,868 | 4,225 |

The peer's TX-to-guest frame count matches the guest RX delta exactly; its
guest-to-peer counters include four additional 60-byte pre-sample frames
while the static address was probed/announced. The peer observed exactly
three ARP probes and two announcements in each lane. Peak echo bytes
outstanding were 4,096 and peak out-of-order bytes zero. Peer retransmit
count was zero on all three lanes. Twenty-six sequential native connections
exceed the current per-owner/bridge socket counts and show resource *reuse*,
not a measured absence of heap or DMA leaks.

## Reproducing and limits

Build `init`, `netd`, and the private `net_reliability_test` app with the
repository native x86 app build flags (direct build in each app directory;
this private test is not part of the default `USERSPACE_APPS`). Seal a fresh
private ISO with `tools/prepare_net_reliability_fixture.py --kernel ...
--init ... --netd ... --client ... --limine ... --output ...`.
Use `tools/qemu_test.py --iso ... --markers-file
 tools/net_reliability_markers.json --net-nic-model e1000|virtio-net-pci-modern
 --accel tcg --cpus 4 --qmp-transport stdio --timeout 220 --json` and `--uefi`
for the UEFI case. The test automatically starts only the local controlled
Ethernet peer, and requires both guest markers and peer completion.

Host normal-flow oracle (3), existing network harness (6) and existing peer
transport (6) tests passed. Ten-minute flood/soak, actual link flap behavior,
physical NIC, loss/reorder multi-MiB under live production traffic, broader
socket policy, concurrent multi-client limits and memory-allocation leak
instrumentation remain separate work. The intentionally unanswered ordinary
UDP endpoint is not a link-down or hardware-fault test.
