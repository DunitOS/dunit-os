# Native stock-netd ordinary carrier recovery — 2026-12-26

Scope: private x86-64 QEMU q35, SeaBIOS/OVMF, TCG, 512 MiB, four vCPUs,
controlled localhost-only Ethernet peer. This is a real QEMU virtual NIC
carrier toggle, not physical hardware, a forced netd crash, injected TCP
RST, synthetic address conflict, or a new networking policy. The fixture
uses the actual release kernel, stock netd and native init; the separate
private client receives only UDP|TCP|STATUS (35). No new application rights,
ABI, default image payload, service change or production network source
change. Static IPv4 is covered, not DHCP carrier renewal or IPv6 rebind.

## Procedure and exact assertions

1. Native netd probes and binds `192.0.2.12/24` with DNS `192.0.2.1` and
   a connected route. Resolve `link.du.net.test` to `192.0.2.10` twice, requiring
   one actual DNS A query for that epoch (cache hit on the second lookup).
   Establish an active TCP connection with exact bidirectional 64-byte echo
   and a connected UDP socket with exact 48-byte echo. Keep both open.
2. The harness executes **actual** QMP `set_link` for the isolated
   `dunit-test` device with `up=false`; verify its empty success reply,
   record link loss, and let stock netd's normal polling observe carrier.
   The application's active TCP read wakes with `EPIPE` (not EOF, timeout
   or success); connected UDP also reports `EPIPE`. Verify `nic0 link=down`
   has no IPv4 or DNS address, no IPv4 routes remain, and the same cached
   DNS name now fails `EPIPE` rather than returning stale data.
3. The harness executes actual QMP `set_link up=true` and verifies the
   success reply. Stock netd reports link up and the same static address
   passes a fresh three-probe ARP sequence/announcement before activation.
   Native status and route verify rebind. Resolve the same DNS name twice,
   requiring a new actual wire query and **different** answer `192.0.2.11`;
   the second post-recovery lookup is cached. Both old descriptors still
   fail writes with `EPIPE`. A fresh TCP connection exchanges and verifies
   128 bytes each direction and completes FIN/EOF, and a fresh UDP socket
   exchanges 96 bytes. Application exits cleanly code 0; netd remains alive
   without service restart, failure, or reset/policy intervention.

The local peer independently checks exact MAC/IP/TCP/UDP tuple/checksum,
normal sequence and ACK behavior, exact payloads with deterministic XOR-A5
responses, the actual two ARP probe cycles and exact DNS query/answer
counts. It does **not** send a FIN or RST to the old connection, whose
64 bytes are received and 64 echoed bytes acknowledged before link loss.
The second actual ARP probe cycle independently shows reconfiguration;
only then does the peer leave behind the old stream. The new connection has
a new guest tuple/sequence, the peer verifies all 128 bytes each way and a
real FIN/ACK close. No unexpected post-recovery old stream or UDP payload is
accepted. QMP status is actual command success and native link/config;
physical PHY or arbitrary traffic outside this private peer is untested.

## Native results — same exact artifacts

Kernel SHA-256
`7fc5591e82517759f46aa880c9f95fac855e78fece2c341803afe5f0044048ed`,
private ISO SHA-256
`8d63a467b20829a0fe23eb771167f87b6f2b12ceb85bdd928184f2301eea8ac3`,
archive SHA-256
`4a47649215b55bc40abe91ddb1a16be7f8022eb94fa10cd2c8525dfd747eed8a`.
The actual native private client was built and checked as strict x86 ELF;
init, netd, and kernel are exactly the already-qualified ordinary reliability
artifacts. Reference E1000 uses INTx; modern VirtIO PCI uses VERSION_1,
two split queues, 12-byte headers and existing polling. All three native
lanes passed precisely the same test and both actual QMP acknowledgements.

| Actual lane | Native active TCP wake | Host carrier-loss action | Native static rebind | Host rebind action |
|---|---:|---:|---:|---:|
| E1000 BIOS INTx | 704 ms | 702.6 ms | 6,251 ms | 6,245.6 ms |
| Modern VirtIO-net BIOS poll | 199 ms | 204.6 ms | 6,644 ms | 6,635.2 ms |
| Modern VirtIO-net UEFI poll | 930 ms | 937.0 ms | 6,931 ms | 6,924.6 ms |

Host times are actual QMP action-to-required native marker wall times;
guest wake time starts immediately before the blocking read, and guest
rebind time starts immediately before waiting for native static status.
Small differences are expected. The first two lanes ran concurrently; UEFI
separately. These are QEMU TCG observations, not physical link timing.

Every lane independently saw 24 guest frames (1,760 bytes), 11 peer replies,
3+3 real ARP probes, 1+1 announcements before active traffic, DNS A questions
1+1 for the same name with answers `.10` then `.11`, UDP echoes 48 and 96 bytes,
TCP open/retained-before-loss with 64 bytes each way and new closed stream
128 bytes each way. Peer errors were empty, duplicate TCP bytes zero; the
old transport did not send or receive FIN before loss. The new transport
used source port 49153 and a distinct guest sequence, vs old port 49152.
Guest NIC status at down and rebound snapshots reported RX drops 0 / TX
errors 0 in all lanes. These snapshots precede the final fresh exchanges;
those are instead independently verified on the wire. No netd restart or
fault occurred.

## Reproduction and bounded limits

The first initial run found a harness ordering gap, not an OS carrier bug:
the existing network harness waits for peer completion before actions, so
no QMP carrier action ran and the guest timed out. The dedicated link mode
now performs the authorized carrier actions before requiring peer completion,
like the preexisting IPv6 interactive path. The final strict native tests
require successful QMP actions, real link events, configuration withdrawal
and renewal, old socket outcome, fresh connection, all peer checks and clean
supervisor exit. No behavioral assertion was relaxed. Host normal link peer
oracle (1), previous normal reliability oracle (3), existing network
harness (6) and isolated transport (6) tests passed.

Build `net_link_test` with the repository native x86 app flags. Use the same
validated native stock netd/init/kernel and seal a fresh private image via
`tools/prepare_net_reliability_fixture.py --scenario link --kernel ...
--init ... --netd ... --client ... --limine ... --output ...`. Run
`tools/qemu_test.py --iso ... --markers-file tools/net_link_recovery_markers.json
--net-nic-model e1000|virtio-net-pci-modern --accel tcg --cpus 4
--qmp-transport stdio --timeout 100 --json`, plus `--uefi` for OVMF.
The harness records two existing `[INPUT-TIMING]` records before its final
JSON result and emits actual `[QMP-LINK]` acknowledged commands to the
harness log. This is one ordinary down/up cycle, not repeated rapid flapping,
long sustained packet soak, multi-interface failover, simultaneous active DNS
cancellation, DHCP carrier revalidation, physical NIC or ARM transport
qualification.
