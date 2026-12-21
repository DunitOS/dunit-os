# DNS diagnostics across a DHCP lease change

An assigned IP address, route or DNS server is not proof of Internet access.
The stock DWM Terminal still has no diagnostics grant. This change only updates
how the existing scoped resolver handles applied interface configuration.

The resolver keeps positive and negative DNS cache entries through an unchanged
renewal. Its context includes ordered DNS choices, selected route/source,
participating IPv4 prefixes and routes, and which address families can be
resolved. Lease timestamps are not part of this context. An applied change or
withdrawal clears entries before servicing new requests. A → B → A still has
two transitions if both applied changes were observed. The service observes
the applied view before processing socket requests/results; changes coalesced
inside one ingress iteration are not separate observations.

An active lookup and a reply still buffered in netd are retired on a change.
Full IPv4 withdrawal with no DNS server still returns `EPIPE`; other handoffs
retire old work with `EAGAIN` (`EAI_AGAIN` in the opt-in C adapter). There is no
new retry or deadline, and a result already accepted by the kernel bridge
before the applied change is not revoked. Bytes already handed to the driver
are not retracted. Normal TTL and NXDOMAIN handling are unchanged for a stable
configuration.

Focused pure host tests (no new native target, guest or network required):

```sh
python3 tools/test_net_core.py --filter dns_context --filter dns_handoff \
  --filter dual_dns_resolves_aaaa_and_a_in_one_transaction
```

## Opt-in developer guest qualification

The guest uses the existing net-acceptance executable and identical manifest.
Only the new sealed selector enables this mode; the stock images, Terminal and
legacy developer modes are unchanged. The test only uses the existing scoped
status/routes, resolver and ICMP calls. Do not mix in other developer overlays.

Build and seal a single Full developer ISO separately:

```sh
make iso LIMINE_CONFIG=limine_test_gui.conf IMAGE_PROFILE=full \
  INITRD_OVERLAY="$PWD/tests/fixtures/net-dhcp-dns-handoff"
sha256sum build/microkernel.iso
```

Record the exact staged tree and ISO hash. Independently inspect that ISO before
running either VM: verify the canonical Limine config and exactly one
`/boot/root-archive.bin`; check that the sealed selector and manifest match the
two overlay files, and that sealed netd and net_acceptance_test match the
archive packer's strip-equivalent fresh ELFs from the same tree. Record the
config, archive and ELF hashes; reject extra overlays, alternate config or
stale executables. Passing `--iso` does not attest those bytes.

```sh
python3 tools/qemu_test.py --iso build/microkernel.iso \
  --markers-file tools/net_dhcp_dns_handoff_markers.json \
  --workdir build/net-dhcp-dns-handoff-bios --cpus 4 --accel tcg \
  --timeout 150 --boot-timeout 60 --json
python3 tools/qemu_test.py --iso build/microkernel.iso --uefi \
  --markers-file tools/net_dhcp_dns_handoff_markers.json \
  --workdir build/net-dhcp-dns-handoff-uefi --cpus 4 --accel tcg \
  --timeout 150 --boot-timeout 60 --json
```

Keep full serial, QEMU result JSON and `net-peer.json` in different fresh run
directories and confirm the same sealed ISO for both. Both resolvers are local
to one E1000 connected to a localhost TCP peer. There is no host NIC, DNS
forwarding, public target, production trust setting or new grant. At each
new lease, the first valid ARP announcement already
activates the address. The guest sends a scoped, phase-specific ICMP readiness
request, and the peer releases its echo only after both exact announcements
are observed. An ordinary ARP to reach that peer and the readiness request can
legitimately arrive before the second announcement; no DNS step starts until
the echo. The test must then witness:

1. First lease `192.0.2.2/24`, scoped link/prefix/route/DNS status, and a single
   question to DHCP DNS A (`192.0.2.53`), returning `192.0.2.70` (TTL 180 s).
2. An identical DHCP renewal followed by an ICMP phase barrier, then the
   cached answer. No extra wire lookup is permitted.
3. At the next ordinary renewal Request the peer releases another ICMP
   barrier and holds the one distinct pending DNS lookup without answering.
   The same-address DHCP ACK changes only DNS to B (`192.0.2.54`). The held
   call returns `EAGAIN` before its own deadline; scoped status reflects B,
   and `handoff.test` now goes to B and returns `192.0.2.71`.
4. A later NAK removes the lease. Scoped status/routes must show no IPv4,
   IPv4 route or DNS and the ordinary lookup returns `EPIPE`, with no new
   DNS request. The replacement OFFER waits for this actual serial receipt.
5. The replacement lease `192.0.2.3/24` with DNS B requires a new lookup
   sourced from `.3` and the B answer within the original TTL. Require one
   matching supervised PID, normal exit, matching kernel wait and supervisor
   success. After the final ICMP barrier the peer drains to natural EOF
   after QEMU exits cleanly; only exact link-local RS/DAD can follow the
   barrier and are counted separately.

Host wire/serial/runner tests are independent of the guest:

```sh
python3 tools/test_net_dhcp_dns_handoff.py
```

The held answer is never sent; buffered result retirement has pure host-state
coverage. Keep the existing stock Terminal/no-NIC and static Rust/C DNS gates.
Host tests alone do not attest a native binary, actual DHCP state, or guest
networking.
