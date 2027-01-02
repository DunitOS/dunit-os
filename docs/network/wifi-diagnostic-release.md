# Wi-Fi diagnostic Live prerelease

This separate `wifi-diagnostic-v1-<commit>` GitHub prerelease has one ISO,
`dunit_dwm_wifi_diagnostic.iso`. It does not replace the ordinary Minimal/DWM
release pair, and never becomes the latest normal release. It is **not an
installer and does not qualify Wi-Fi connectivity**.

Boot the ISO in Live mode (for example via Ventoy), open Terminal using the
DWM launcher, then run:

```
wifi-report
```

Share the complete resulting inventory, including PCI vendor/device,
subsystem and revision and any registered network driver names. It does not
scan, associate, request a Wi-Fi password, show SSIDs or MAC addresses, or
claim connectivity. If the cache is truncated or unavailable, the report
explicitly says the inventory is incomplete. `nmcli diagnose` may be refused
with EACCES; Wi-Fi list/rescan/connect is currently unsupported. Do not send
passwords or other credentials.

The diagnostic ISO carries exact reviewed firmware files and corresponding
license/WHENCE data only. It retains current-build DWM applications except the
installer and Welcome worker. Its single boot entry selects volatile Live
mode with no persistent disk mount; the installer modules and both Welcome
configuration aliases are excluded. The ordinary Terminal raw disk diagnostic
is refused. This is intentionally not an installed update or RF/association
test.

An isolated workflow builds the exact current source, qualifies the image
and its graphical Terminal on BIOS and UEFI in QEMU without disks or NICs,
checks its exact firmware/license and image digests, and only then publishes
one ISO as a non-latest prerelease. It does not prove a particular physical
laptop can boot or connect.
