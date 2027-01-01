# Live DWM Welcome

The DWM release profile includes a native retained SDK application in the
sealed archive path `/system/libexec/gui_welcome`, and the exact Live policy
`/system/boot-services/live-welcome.policy`. The Minimal release does not
include either. No boot-only app is added to the ordinary launcher startup
list.

The DWM compositor starts the one Welcome window with the current screen
geometry and application title only when its sealed policy matches and the
kernel's read-only `installer.status` confirms a Live installer payload.
Installed ESPs omit that module, so ordinary installed DWM does not
autostart Welcome even when booting the same archive. Compact installed DWM
and private desktop fixtures remain outside the launch route.
Only the stock DWM boot configuration packages the Live policy. Developer
SDK and smoke configurations may carry the same installer payload and
sealed executable, but omit the policy so their manually launched
compositor does not start an unrelated modal Welcome client.

The English SDK window uses the stock Dunit PNG mark, retained text,
Buttons, Inputs and the existing desktop DSS token/font watcher. It
provides a guide, actual kernel/display information and a three-mode
installer. The initial text and actual theme colors do not depend on
hardcoded light/dark palettes.

## Installer authority

The existing privileged compositor launches the **unprivileged** sealed
Welcome binary through the ordinary native GUI handshake, passing only one
anonymous nonblocking close-on-exec local-packet endpoint. A bounded worker
thread in the compositor handles the other endpoint. No generic terminal
command, raw disk handle, named socket, or inherited system-control
privilege goes to Welcome. On startup the GUI verifies that its direct
`install.dunit` diagnostic is denied. The shared typed wire admits only
List, Free, Partition, Whole, Apply and Cancel requests; all names and
numeric bounds are checked. The broker binds one preview to one token and
the kernel binds retained plans to the requesting process identity.
A new preview/cancel invalidates the previous plan, and an Apply consumes
it. A lost or ambiguous response is not success and cannot trigger an
automatic retry.

Free space and selected-partition modes use the preservation path documented
in [install-preserving.md](install-preserving.md). Whole-disk mode requires
a separate read-only preview, original metadata recheck and typed ERASE
confirmation. All selected contents are explicitly destructive. There is
no automatic shrink, no writes by preview, and no UI claim that 4Kn,
physical NVMe, or the protected System/Data PBC installer is qualified.

## Acceptance

```
python3 tools/test_live_welcome.py --iso build/dunit_dwm.iso --accel tcg --free
```

The test creates only fresh regular image files. QMP performs actual mouse
clicks and types destructive confirmation into the SDK control. It checks
preview/cancel leaves the disk byte-identical, actual whole-disk commit
matches the entire embedded ESP, direct UEFI disk boot opens the desktop
without Welcome, and optional free-space mode preserves every neighboring
byte. Host wire and profile tests independently check malformed requests
and Minimal exclusion. Dark/light runtime fixtures both rendered the actual
same themed application; these software QEMU tests do not qualify physical
firmware or a complete release inventory independently of the release CI.
