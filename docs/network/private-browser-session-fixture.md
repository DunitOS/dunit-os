# Private HTTPS session fixture (M8/N6)

This is a test of one supervised worker and one client channel, not a feature
of the stock image. The test binary is built separately and is absent from
the normal application lists. An explicit overlay puts its binary and catalog
in the archive-backed sealed boot namespaces. Unchanged PID 1 starts the
worker once with outbound TCP scope (also sufficient for native DNS), with
no root, status, raw, listener, or low-port grant. It starts a normal control
child with no channel, then a distinct bridge child with exactly its two
pipe ends. The bridge tests socket denial; the worker, not the bridge, owns
the network grant. No endpoint file or process ID supplies authority.

Each run selects a single case through the sealed overlay. **close** drops
the request pipe without a fetch. **missing-trust** permits one explicit
request but has no trust file, so the broker returns unavailable without
calling the HTTP client. **fetch** accepts one explicit request from the
bridge and uses the existing verified HTTPS client for the fixed, isolated
`https.du.net.test/viewer` fixture response: no request URL from callers,
redirect, proxy, cookies, cache, persistent data, or replay. It requires the
expected HTTP 200 body. The reply pipe closes after one result, and the worker
waits for its bridge child. This is a private diagnostic bridge, not the DWM
Response Viewer, its renderer, the developer DBNT service, or a browser port.

Host checks:

```sh
rustc --edition 2021 --test userspace/system_apps/net_browser_private_fixture/src/session.rs \
  -o /tmp/dunit-private-session-host
/tmp/dunit-private-session-host
python3 tools/test_net_browser_private_fixture_host.py
```

To prepare an explicit private overlay from a separately compiled native
`net_browser_private_fixture` ELF, run:

```sh
python3 tools/prepare_net_browser_private_fixture.py \
  --worker <separately-built-fixture-elf> --case fetch --output <new-private-directory>
```

Never stage the ELF in the release build's userspace output or add the overlay
to a release build. All three overlays use the same static test IPv4 address
on the loopback-only synthetic Ethernet peer. Only the positive overlay
borrows the existing developer test bundle, at a distinct sealed test path.

For the opt-in guest check, build a **disposable** DWM-based ISO with that
one overlay, then use an explicit ISO and independent private work directory:

```sh
python3 tools/qemu_test.py --iso <private-fixture-iso> --workdir <new-run-directory> \
  --net-browser-private fetch --net-browser-private-worker-sha256 <64-hex-ELF-hash> \
  --qmp-transport stdio --accel tcg --boot-timeout 120 --timeout 180
```

The runner authenticates the selected worker bytes by the given SHA-256,
checks the exact case/catalog/config/test-trust files and only the canonical
BIOS DWM Limine config that selects that root archive. It refuses stock
images, combined peers, external NIC arguments, alternate firmware,
interactive input, injection, and disk/build or scratch-disk options. Repeat for
`missing-trust` and `close` with their own sealed ISO and run directory.
The positive lane requires the static Ethernet probe, DNS for the fixed test
alias, exactly one ordinary GET and one completed response at the peer, and
the verified body at the client. The negative lanes still require the same
static probe but no DNS or HTTP. All lanes require ordinary-child refusal,
bridge completion, the PID 1 clean exit/reaping marker, and a bounded drain
to remote Ethernet EOF after QEMU shutdown before reporting final counts.
The existing full developer browser suite and stock DWM matrix keep their original gates.
No guest qualification, public networking, stock trust publication, real
Viewer integration or N6 completion is claimed here.

## Actual Response Viewer (private development image)

`viewer-fetch` and `viewer-close` exercise the existing Browser/Response
Viewer window, not the bridge stand-in above. Build **only the separately
sealed fixture copies** of `net_browser_private_fixture`, `gui_server` and
`gui_browser` with `--features private-viewer-fixture` (the same native target
and pinned dependencies as their usual build). Keep those ELFs outside the
normal userspace staging directory and pass them to
`prepare_net_browser_private_fixture.py --worker ... --compositor ... --viewer
... --case viewer-fetch --output ...` (or `viewer-close`). Only the exact
three-binary private overlay in a disposable DWM build omits the competing
ordinary compositor service. The boot catalog still gives its existing
scope-2 grant to the sealed worker only. This worker starts the one sealed
compositor with a clean environment and private close-on-exec pipe ends. The
first deliberate keyboard-launcher or dock activation of the canonical
Browser entry may receive those ends. Startup, policy, transfers, and later
ordinary Browser launches never acquire that channel.

Run the existing BIOS/TCG private harness with that case, the sealed worker
SHA-256 and `--net-browser-private-viewer-identity-sha256` set to the SHA-256
of the overlay's `system/boot-services/browser-private-viewer-v1.json`. The
harness performs the ordinary keyboard launcher interaction, captures the
blank Viewer before any DNS or HTTPS, types the reserved fixture address
without submitting, and activates the real Fetch button. It then opens the
normal Viewer again, without a lease, and closes both windows. The close
control does not type or fetch. The peer accepts exactly one request and
completed response in the positive case, zero in the control, and drains to
EOF. Viewer, compositor and worker evidence must agree on one authorized
child PID and a normal Viewer reap. The renderer denial checks remain active.

After each phase marker the test gives scanout the same fixed 500 ms settle
used by the stock Viewer test, then takes one raw screenshot. The 1080p
fixture checks the translated 680×440 client edges and the pinned dark-theme
URL, body and status regions, not the titlebar, toast or whole-frame inequality.
The ordinary status-glyph tile matches all eight previously visually verified
stock captures (both firmware types, with and without a NIC); its field and
body must be blank. The private opening also requires blank field/body and
visible non-ordinary status. The positive response needs changed status and
visible content in the URL and body. A mismatch stops the scene without
further input or screenshot attempts and retains the original PPMs and
`private-viewer-capture-failure.json` with the failed phase and captured hashes.

Qualification additionally requires visual review of the stored raw
`viewer-before.ppm`, `viewer-response.ppm` (positive case only) and
`viewer-ordinary.ppm`: confirm the empty opening field/body and exact private
prompt (“Enter an HTTPS address, then choose Fetch.”), the exact HTTP 200
status and returned body in the positive image, and the empty ordinary
field/body with the exact stock unavailable message. In the close control no
response image is expected. `private-viewer-captures.json` records hashes
and explicitly marks this review as required. A serial marker or a changed
pixel hash alone does not qualify the Viewer. These are isolated functional
controls, not tests of cancellation during a synchronous request. Neither
this overlay nor its test trust ships in a release.
