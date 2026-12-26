# Native DHCPv4 carrier re-acquisition

This opt-in acceptance uses stock netd and its normal supervisor, the private
`net_link_test` app built with `--features dhcp-carrier`, and an isolated
localhost QEMU Ethernet peer. The app receives only its existing grant 35
(UDP, TCP, STATUS). There is no new production driver, network ABI, privilege,
policy or default boot app. The static carrier fixture remains the default
build of the same app.

## Ordinary carrier cycle

- The peer validates a fresh DHCP DISCOVER, OFFER, REQUEST and ACK with the
  same selected transaction and real checksummed wire frames, assigning
  192.0.2.2/24, DNS 192.0.2.53, and the two existing classless routes (one
  through 192.0.2.254 and one on-link). The valid lease duration is 120 s,
  renewal 60 s and rebind 105 s.
- Three actual ARP probes and two announcements precede the deliberate
  disconnect. The same DNS name is resolved twice, with exactly one wire
  IPv4 A query, then an open TCP stream and connected UDP socket each pass
  a deterministic byte-exact echo (64 and 48 bytes respectively).
- The QEMU harness executes `set_link` on its own isolated socket NIC and
  records the successful QMP reply. No peer FIN, RST, NAK, or conflicting
  address triggers the loss. The actual guest blocking TCP read wakes
  with EPIPE; the UDP descriptor returns EPIPE; no IPv4 address, route or
  DNS remains, and the old name cannot be looked up through stale cache.
- A second real, acknowledged QMP link action reconnects. A new complete
  DORA with a distinct transaction chooses 192.0.2.3/24 and DNS
  192.0.2.54. Three more probes and two announcements are verified.
  The connected and classless-gateway routes return; the obsolete
  198.51.101.0/24 on-link route does not. This checks exact route
  telemetry, not a fresh remote-prefix data-plane transfer.
- The same name is resolved twice again; the only new wire IPv4 A query
  uses the new source address and DNS server and returns a different
  answer. DNS TTL is a legitimate 180 seconds, longer than the guest's
  bounded re-acquisition and DNS operations, so expiry does not explain
  replacement. Both old descriptors still return EPIPE when used after
  rebind. A new TCP stream (new guest IP, source port and sequence) echoes
  128 bytes in each direction and closes cleanly with FIN/EOF. A fresh
  connected UDP socket echoes 96 bytes. The exact supervised test PID
  exits and reaps once with status zero; netd does not restart.

Both the DHCP lease and classless routes are supplied by the isolated
fixture only; all addresses are documentation-network addresses and no
external traffic or third-party service is involved.

## Verified native runs

QEMU 10.0.13 x86-64 q35 TCG, 512 MiB, four vCPUs. Firmware/NIC:

| Lane | Guest carrier-loss wake | Guest rebind | Host QMP loss to verified withdrawal | Host QMP up to bound |
|---|---:|---:|---:|---:|
| E1000 BIOS (INTx) | 461 ms | 5919 ms | 465.4 ms | 5899.3 ms |
| modern-only VirtIO PCI BIOS (PCI_CFG poll) | 1012 ms | 6707 ms | 1052.8 ms | 6680.3 ms |
| modern-only VirtIO PCI UEFI (PCI_CFG poll) | 215 ms | 6065 ms | 287.9 ms | 6030.2 ms |

All three DHCP gates passed, with 32 guest Ethernet frames / 3368 bytes,
17 peer responses per lane, distinct DORA transaction IDs, 3+3 probes,
2+2 announcements, exactly 1+1 wire A queries (answers 192.0.2.10 then
192.0.2.11), 48+96 UDP bytes, two TCP connections (64+128 bytes each
direction), zero duplicate TCP payload bytes, and no peer errors.
The old stream was still open at the peer when carrier changed; only the
new stream had clean FIN exchange. Guest NIC snapshots at address bind
and withdrawal had zero RX drops/TX errors. These are point-in-time
counters, not leak or final high-volume tests.

A fourth native regression of the default static carrier fixture on
reference E1000 BIOS passed using the same stock kernel/init/netd and
the default-feature client: 24 frames/1760 bytes, 11 peer responses,
three probes per epoch, one announcement per epoch before test
completion, exact fresh TCP/UDP and DNS, zero duplicate TCP bytes and
no errors. Guest loss wake/rebind 718/6970 ms.

Host regression: 20 transport tests including the new normal two-lease
oracle and previous static carrier test, six harness tests (including
peer selection and exclusive local backend), 12 existing DHCP/DNS
handoff tests. Strict ELF checks and archive/ISO payload comparison
passed for each client via the existing private fixture packer.

Input SHA-256 values for the final native runs:

```
kernel      7fc5591e82517759f46aa880c9f95fac855e78fece2c341803afe5f0044048ed
init        482fe6be1a60a37627cca6bc34ea26b8fee8bf00cb4012bab5e33b48eab4e77c
netd        0b300891afab2d3db51c619360aeebcac2a14c0ea0f77397435a60b9dac7dcc0
DHCP app    35a66a4918321dd828de396f2d03258779a0d94b6d3400564828cbaadfc764a6
DHCP archive 9207392db2237553a44f0bed7189d021bb07c9f8ae29d3528704e074c97463c7
DHCP ISO    816293370e4fced320aa5f1ed9db5824bb949a843c686268ebddb849ee432e0a
static app  de3b33dbadd4406b363b351ce362285a736f57f573deefb0b82c5b16c0e416a3
static archive 01744a42cad12e9afeb3512041a7d2c5f598263b79c1c84308f4ff520e06d7d1
static ISO  89a0f7c95acaaf05cb5fe76387edd549d2a9441ed5e42516c84a1b6af7565c03
```

The exact earlier eleventh kernel was restored after the disposable
environment reset, with separate stock init/netd binaries previously
built from the same source stage for the resource-graph acceptance.
The DHCP and static fixtures used these exact same input binaries. The
first two DHCP lanes ran concurrently; UEFI and static regression also
ran concurrently. Timing is a finite emulated recovery observation,
not a physical NIC, Internet, latency benchmark, multi-NIC handoff,
ARM runtime or indefinite soak qualification.

## Reproduce

Build the private `userspace/system_apps/net_link_test` native release
application with the normal x86 bare-metal SDK target and the optional
`dhcp-carrier` Cargo feature. Use the existing stock kernel, init, netd,
and pinned Limine:

```sh
python3 tools/prepare_net_reliability_fixture.py --scenario dhcp-link \
  --kernel build/kernel.elf --init build/apps/init --netd build/apps/netd \
  --client build/apps/net_link_test-dhcp --limine limine \
  --output build/net-dhcp-link.iso
python3 tools/qemu_test.py --iso build/net-dhcp-link.iso \
  --markers-file tools/net_dhcp_link_recovery_markers.json \
  --net-nic-model virtio-net-pci-modern --accel tcg --cpus 4 --mem 512M \
  --qmp-transport stdio --boot-timeout 120 --timeout 150 --post-boot-delay 1
```

Add `--uefi` for the modern UEFI lane; use `--net-nic-model e1000` for
reference BIOS. Use the default-feature app, `--scenario link` and
`tools/net_link_recovery_markers.json` for the static regression.
