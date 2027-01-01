# Protected installed network service v1

An explicit `--network-v1` option to `tools/pack_protected_installer.py`
requires the protected PBC session. The matching build option is
`INSTALLED_NETWORK_V1=1` alongside `INSTALLED_SYSTEM_V1=1` and
`INSTALLED_PBC_V1=1`. The normal protected image remains unchanged.

The immutable System payload contains the exact marker
`/system/share/dunit-network.v1`, the native netd ELF, a closed single-interface
service manifest and the stock DHCP configuration. The pre-publication boot
check rejects a malformed marker or one without the protected terminal
session. Only the suspended, verified installed init receives the existing
owner-bound network root, separately from its managed filesystem handle.
The ordinary shell receives neither root. Init issues the existing packet and
service grant for NIC 0 to netd, supervises bounded restarts, and retires it
when the terminal exits. No new public ABI or raw network authority for PBC
is introduced.

`tools/test_installed_network.py --iso <protected-live.iso> --bundle <bundle>`
creates a fresh disposable regular 512 MiB NVMe image, installs from UEFI, then
boots the installed System twice against an isolated localhost QEMU Ethernet
peer. It checks initial DHCP retry, revalidation of the saved lease on cold
boot (INIT-REBOOT), three RFC 5227 probes, two announcements, exact ARP and ICMP
replies, managed storage denial to the ordinary shell, clean Data fsck, and
unchanged ESP/System digests and GPT. The host tests also reject malformed
network markers and altered service policy.

This is Ethernet DHCP groundwork, not a Wi-Fi driver, general Internet
access, HTTPS package fetching, or a full rolling OS update. There is no
public endpoint or external access in this test. Production HTTPS trust,
scoped connect service, and radio transport must be qualified separately.
