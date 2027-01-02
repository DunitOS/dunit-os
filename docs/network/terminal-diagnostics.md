# Network diagnostics in the DWM Terminal

On the DWM release image, open **Terminal** from the dock and run:

```text
nmcli diagnose
```

This command reads local interface and route status. It does not configure
networking, send a ping or a DNS query, or test Internet reachability.

## Wireless adapter inventory from a Live image

Boot the diagnostic image in Live mode; do not install or format a disk for
this inventory. On an existing image without `wifi-report`, use `lspci` and
`devs` in either the kernel terminal or DWM Terminal. The PCI `class=0x02
subclass=0x80` row identifies a wireless/network-other candidate, and `devs`
lists registered drivers separately. Older `lspci` output does not include
subsystem IDs or PCI revision, so do not infer them from model names.

On an image rebuilt with the new command, run this exact command in either
terminal (no arguments):

```text
wifi-report
```

The report reads only the existing bounded PCI cache and rechecks the fixed
identity registers of cached type-0 class `02:80` functions. It reports
vendor:device, subsystem vendor:device, PCI revision, cached/verified/
unavailable counts and whether the cache was truncated. An unavailable or
truncated cache is not proof that hardware is absent. Registered network
driver names are a separate inventory, not evidence of wireless association.
No device rescan, BAR access, Wi-Fi scan, configuration change or connection
is performed; the command does not print a MAC address, SSID or password.
Share just this output and the Live release/image identity if volunteering a
hardware report. Do not send Wi-Fi passwords.

If available, `nmcli diagnose` may report missing status permission (`EACCES`)
in an ordinary DWM session. This is not a network-down result. Current
`nmcli device wifi list`, `rescan` and `connect` return exit 8 (`EOPNOTSUPP`):
there is not yet a qualified managed-radio control path. Do not enter a password
or interpret PCI identification as successful Wi-Fi association or Internet.

## What to expect on first boot

DWM starts the supervised `/system/libexec/netd` automatically. On its first
supported Ethernet interface, the stock configuration requests an IPv4 address
using DHCP. With a supported QEMU adapter and a responding DHCP server,
`[NETD] DHCP bound …` in the boot log means the guest accepted a lease. A lease
does not by itself prove that DNS or the Internet works. No manual service
startup is needed; `netd` is a service, not a ping command.

The ordinary DWM Terminal has no network status permission, even when
`netd` has a lease. In that session the command prints:

```text
nmcli: network diagnostics unavailable: this session has no network status permission
```

That message does not mean the network is down. It means the command could
not inspect it. Granting ordinary sessions narrowly scoped access is still
open. Minimal and Archive Recovery do not ship this command or start `netd`.

## With an existing status grant

A client launched with the existing `SCOPE_STATUS` permission can distinguish
an empty interface list, a down link, and an up link with or without a reported
IPv4 address. A default IPv4 route is reported only when a separate route
snapshot shows one on an active interface. Unavailable route telemetry is
not treated as an absent route. DNS server configuration is not DNS
reachability; the result always ends with `DNS and Internet reachability: not tested`.

Exit 0 means the read-only status snapshot was printed, not that networking
works. Exit 1 means status was unavailable or invalid; exit 3 means the
status grant or reply timed out. Route information can be unavailable while a
valid interface snapshot is still printed. The existing `general status`,
`device status` and `device show` output and exit behavior are unchanged.
`nmcli device wifi` still reports that Wi-Fi control is unavailable.

## Stock image qualification

With QEMU/KVM available, build and test the unchanged DWM release image:

```sh
make iso-dwm
python3 tools/test_dwm_release_network.py --iso build/dunit_dwm.iso --accel kvm --firmware both
```

BIOS and UEFI each run with virtual E1000 and with no NIC. The loopback-only
peer checks DHCPv4 acquisition, route use, renewal, withdrawal and replacement
on E1000. All four cases require the stock graphical Terminal to report the
missing status grant, return status 1 and continue running. There is no ISO
overlay or extra grant. This gate does not qualify public Internet, DNS,
HTTPS, physical network devices, or the full M8/N6 roadmap.
