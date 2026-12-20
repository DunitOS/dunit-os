# Response Viewer on the DWM release image

Open **Browser** from the DWM launcher. The Response Viewer starts with an
empty URL and does not send a request on its own. On stock DWM it says
**HTTPS service not included in this image.** This does not mean DHCP failed
or that the machine is offline; the image ships Ethernet networking but not
the HTTPS service. Terminal still follows the separate
[network diagnostics policy](terminal-diagnostics.md).

Where an image declares the supervised service, a missing endpoint is reported
as not ready, and an unreadable or malformed endpoint as unavailable. A published
endpoint is not a DNS or HTTPS success claim. The viewer remains unprivileged,
and neither boot catalog nor service authority is changed by this UI. If the
viewer's local bridge pipe breaks, the next explicit Fetch may open a new one;
the failed request is not replayed by the viewer. An HTTP or policy reply
does not disconnect the bridge.

## Verification

Run the base host checks without building or running QEMU:

```sh
rustc --edition 2021 --test userspace/system_apps/gui_browser/src/readiness.rs \
  -o /tmp/dunit-viewer-readiness-host
/tmp/dunit-viewer-readiness-host
python3 tools/test_dwm_viewer_readiness_host.py
python3 tools/test_dwm_release_network_host.py
```

With a fresh stock DWM release ISO, run the usual isolated loopback/no-NIC
matrix plus the Response Viewer check:

```sh
make iso-dwm
python3 tools/test_dwm_release_network.py --iso build/dunit_dwm.iso \
  --accel kvm --firmware both --viewer
```

The runner checks the actual stock archive for a normal launch entry with no
arguments or autostart, and for absence of the broker, test policy and trust
data. It uses the graphical launcher and close shortcut twice, checks the
same catalog-absent state and no startup fetch in each opened window, requires
the renderer denial witness and clean close, and saves the two viewer frames
in each lane. Inspect the saved captures for an empty URL and the exact message.
The existing link/DHCP/routing and restricted Terminal witnesses still apply.
This checks stock presentation, not DNS/HTTPS, Internet access, or hardware.

Separately, keep the full existing developer browser suite:

```sh
python3 tools/qemu_test.py --build --markers-file tools/net_browser_markers.json \
  --accel tcg --qmp-transport stdio --cpus 4 --boot-timeout 180 --timeout 360
```

Only its private desktop fixture passes an explicit `--open-url=…` argument
for the isolated peer, and the window paints before that request runs. The
runner waits for the response to be painted too, before shutting down. Retain
the existing host peer and guest positive/negative, renderer-isolation and
service restart evidence. The developer overlay's boot grants, network policy
and test trust material are not part of any release image. Neither check
qualifies a stock HTTPS broker or changes trust, network rights or TLS.
