# Native Ethernet queue and boot service

The maintainer approved the copied-batch design in the
[packet authority decision](packet-authority-proposal.md). The first device is
the QEMU 82540EM E1000 on legacy INTx. `NetDeviceGrant` (95) publishes a
nontransferable device handle to a live direct child of the boot supervisor.
`NetQueueOpen` (96) opens a process-local native descriptor. Device control and
queue access use bits `NET_CONTROL` and `NET_RAW`, with `READ` and `WRITE`
attenuating operations. See the [ABI description](../../abi/README.md#native-ethernet-packet-queue).

GUI boot starts the supervisor from the boot archive and supplies the
`DUNIT_NET_ROOT` handle number. The supervisor accepts grants only from
`/system/boot-services`, using executables from `/system/libexec`. Both
namespaces are sealed after archive population. Regular app launches and
mutable service manifests cannot obtain this bootstrap permission. Init
delivers the granted handle number in sender-attested IPC and retires the
child if delivery fails. The default manifest grants read and write to netd.

Queues share one NIC generation. Same-process dup shares the generation,
and the final descriptor close or final device-handle close ends it. Process
teardown also closes live queues. Revocation wakes readiness waiters and
ignores stale generation tokens. Spawn excludes the queue even when the
descriptor's close-on-exec flag was cleared. Kernel DMA and device registers
stay private.

Write validates the entire copied batch before publishing a prefix. Read
reserves a CPU-owned snapshot and consumes frames after copying into checked
user pages. Mapping faults preserve the reserved frames. Deferred IRQ or timer work
reclaims TX and drains bounded RX without allocating. Stop masks causes,
excludes the IRQ handler, verifies reset and clears PCI bus mastering before
releasing DMA. An unverified stop quarantines the NIC.

## Ethernet controllers

| Controller | PCI ID | QEMU device | Queue service |
| --- | --- | --- | --- |
| Intel 82540EM | `8086:100e` | `e1000` | QEMU PIC INTx 10/11, polling on physical PCI |
| Intel 82544GC copper | `8086:100c` | `e1000-82544gc` | QEMU PIC INTx 10/11, polling on physical PCI |
| Intel 82545EM copper | `8086:100f` | `e1000-82545em` | QEMU PIC INTx 10/11, polling on physical PCI |
| Intel 82574L | `8086:10d3` | `e1000e` | Polling |
| Realtek RTL8139C/C+ | `10ec:8139` | `rtl8139` | Legacy I/O, 32-bit DMA and polling |
| Realtek RTL8168H/8111H | `10ec:8168`, XID `541` | — | PCIe BAR2, 32-bit DMA and polling |
| Transitional VirtIO-net | `1af4:1000` | `virtio-net-pci` | Legacy I/O, split queues and polling |

All backends use the same copied frame queue and capability. The PCI and
register probes validate the transport before hardware acquires DMA
addresses. Polling uses bounded timer work while the queue is open.
The 82544GC profile requires conventional PCI because of its PCI-X transmit
alignment erratum. The first four Ethernet ports with successful probes
receive `net0` through `net3` in PCI scan order. Discovery logs each port's PCI
address for the boot catalog.
[Queue owner](../../kernel/src/drivers/net/packet.rs) ·
[Discovery](../../kernel/src/drivers/net.rs)

The MSI A520M-A PRO reference machine reports RTL8168H/8111H, PCI `10ec:8168`
revision `15`, subsystem `1462:7c96`, XID `541`. Dunit uses PHYAR to
configure 10/100/1000 autonegotiation following FreeBSD's sequence, with
DMA retirement gated on FIFO drain, reset and PCIe transaction completion.
Linux brought up the same port with `rtl8168h-2_0.0.2`. Dunit register and
DMA models cover start, transfer and failed stop. Cold boot, link speed,
frame exchange and a supervised restart on the MSI board are pending.
[Dunit driver](../../kernel/src/drivers/net/rtl8168.rs) ·
[FreeBSD MAC](https://github.com/freebsd/freebsd-src/blob/main/sys/dev/re/if_re.c) ·
[FreeBSD PHY](https://github.com/freebsd/freebsd-src/blob/main/sys/dev/mii/rgephy.c)

## Wire verification

The reference netd accepts an optional address and prefix such as
`192.0.2.2/24` in the boot archive at `/system/boot-services/netd-ipv4.conf`.
It responds to ARP and ICMP for that address. Without this file, netd starts
DHCPv4 and responds after a validated lease. See
[IPv4 configuration and transport verification](ipv4-services.md).

Run the isolated wire and restart test with
```sh
python3 tools/qemu_test.py --build --markers-file tools/net_live_markers.json \
  --cpus 8 --accel tcg --timeout 420 --boot-timeout 180
```

Reuse `build/microkernel.iso` with `--iso` and `--net-nic-model` for each QEMU
model in the table. Use a distinct `--workdir` for each BIOS and `--uefi` run.
Use `--net-test` with the 82540EM for the dedicated INTx diagnostic.
[Harness](../../tools/qemu_test.py)

On 8 December 2026, the six QEMU models passed the wire suite with both
SeaBIOS and OVMF, using four TCG vCPUs and the DWM profile with the boot-service
fixture. Each run exchanged ARP, ICMP, UDP DNS and TCP and repeated the
exchange after a supervised restart and queue revocation. A separate run
placed an unsupported PCI NE2000 first and verified that the 82540EM
received `net0` and passed the same test.
[Wire assertions](../../tools/net_live_markers.json)

The production `netd` also passed the DHCPv4 conflict, acquisition, renewal
and lease replacement scenario under UEFI on 82540EM, 82574L, RTL8139 and
transitional VirtIO-net. [DHCP assertions](../../tools/net_dhcp_markers.json)

The follow-up review matched Intel discovery to its queue admission checks
and fixed a readiness notification when RTL8139 reclaims TX slots during a
write. Host regressions cover both cases. All six models passed the UEFI
wire suite again after the changes. The 8 December 2026 Full-profile
acceptance run also passed on all six models under OVMF with four TCG vCPUs.
It verified configuration rollback, capability isolation, ICMPv4/v6,
TLS 1.3 with packet impairment, the 24-cycle TCP/DNS soak and supervised
`netd` restart with active sockets.
[Acceptance assertions](../../tools/net_acceptance_markers.json)

The same day, a two-port E1000 run under OVMF verified IPv6 SLAAC/RDNSS,
HTTPS, POSIX `AF_INET6` resolver/TCP/UDP, Happy Eyeballs and live link
failover. [IPv6 assertions](../../tools/net_ipv6_markers.json)

The 18 November run checked two ARP/ICMP/UDP DNS exchanges with an isolated
host peer, process restart, stale queue revocation and desktop startup.
The unmodified DWM profile booted the reference service separately.
See the [verification receipt](../verification/native-packet-2026-11-18.json).

Physical recovery, sustained traffic and MSI/MSI-X qualification remain open.
