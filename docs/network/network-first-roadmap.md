# Network-first engineering direction

DunitOS should be a dependable native workstation for connected applications and
network operations. Security and stability are design and qualification goals,
not claims of immunity, physical-device compatibility or a completed stack.
This page prioritizes the existing M8 roadmap without changing public ABI,
network authority, installed formats or POSIX compatibility.

The [defensive assurance programme](../architecture/defensive-assurance.md)
tracks threat-model assumptions, evidence and remediation independently of
feature work.

## Priorities

1. **Predictable ownership.** Preserve the kernel-owned packet/DMA boundary and
   the existing service and application capability contracts. A native SDK
   resource must only describe and operate on resources it actually owns.
   Keep the POSIX adapter independent: compatibility does not grant authority.
   Document what operations are supported, what requires a grant, and what
   error is returned when a service, lease or interface is unavailable.
2. **Reliable operation.** Qualify ordinary traffic under sustained workload,
   connection loss, link recovery, DHCP and DNS changes, timeouts, service
   restart and clean shutdown. Prefer bounded queues and explicit results over
   infinite waits, silent data loss and hidden retry. Preserve old sockets'
   documented terminal outcome; do not silently revive them as new resources.
3. **Trustworthy clients.** Keep certificate and hostname validation on by
   default, report time/trust-store/resolver failures truthfully, and do not
   silently fall back to unauthenticated transport. Qualify actual supported
   HTTPS clients and ordinary applications through controlled endpoints.
4. **Operator experience.** Make interface, address, route, DNS, connection and
   service health diagnostics useful enough to distinguish a configuration
   issue from a driver, resolver, peer or local resource problem. Prefer
   existing native CLI and SDK interfaces; do not invent capabilities solely
   for display. Expose relevant counts and errors through authorized paths.
5. **Compatibility and portability.** Keep native and POSIX socket behavior
   separately tested. Build and verify supported applications on each ISA,
   and distinguish x86 QEMU network evidence, private ARM mechanisms, real
   ARM network/session support and physical platform qualification.

## Ordered acceptance work

- [ ] Add a reproducible long-running normal TCP/UDP/DNS workload to the
  isolated QEMU network peer on at least E1000 and modern VirtIO-net; report
  completed transfers, elapsed time, throughput, retries and available queue/
  resource accounting. Extend the existing N0/N3 duration/transfer gates rather
  than substituting startup markers.
- [ ] Prove ordinary link-disconnect/reconnect, timeout and lease-change
  behavior with the same service and with a supervised restart; record
  recovery time and observed errors, descriptor retirement, and distinct
  state after the new connection is established. Use only a controlled peer.
- [ ] Extend the native SDK resource ownership observations to the actual
  supported network owners: creation, ordinary data movement, EOF/explicit
  close, failed creation and service retirement. Do not equate metadata with
  permission, fabricate an owner on failure or promise a global resource graph.
- [ ] Qualify a useful ordinary operator diagnostic through the native SDK,
  including the difference between unavailable network, timeout and successful
  resolution/connection. Reuse existing network status/diagnostic contracts.
- [ ] Measure baseline and repeated ordinary workload resource counts, recovery
  and throughput across the supported QEMU controller and firmware matrix.
  Define budgets from measured results; retain failures and regression
  evidence. Add physical-device and ARM network qualification separately.

Changes to public rights, firewall/listener policy, persistent configuration
formats, untrusted application admission or broader network permissions need
their own reviewed contract. See the [technical network roadmap](../../DUNIT_OS_TECHNICAL_ROADMAP.md#m8--networking-and-platform-services),
[packet queue](native-packet-queue.md) and [application sockets](application-sockets.md).
