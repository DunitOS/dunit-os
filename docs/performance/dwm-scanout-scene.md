# DWM 1080p scanout scene

This optional P3/G2 fixture drives a normal unprivileged gui-v1 client through
one fixed scene on QEMU Bochs VBE and VirtIO-GPU 2D. It is not part of the stock
DWM image, adds no rights, and does not change window policy.

```sh
python3 tools/test_dwm_scanout_scene_host.py
python3 tools/test_dwm_scanout_scene.py --prepare-only
python3 tools/test_dwm_scanout_scene.py --accel tcg
```

The runner packages an SDK application and a temporary setup document, then
boots the same built ISO on both devices. Both lanes use OVMF, 4 vCPUs, a QEMU
xHCI USB tablet and no NIC. The absolute tablet is intentional: a relative
PS/2 stream makes the compositor use its software cursor, which blocks direct
promotion. Existing GPU scanout tests still own DMA retirement/fence coverage.

The scroll frame also checks a shared-backing change: the direct presenter
uses dirty-only transfers for the same active backing, not merely the same
client. A replacement handle first receives a complete frame, and batched
commits retain the accumulated dirty bounds when the backing stays active.

The fixture uses the ordinary configured maximize/restore shortcuts with a
zero-decoration, zero-reservation work area. Default DWM maximize leaves panel
and decoration space; observing it is not evidence of fullscreen promotion.
The private scene also disables animated desktop widgets, including the
uptime clock, so its frame comparisons still cover all non-cursor pixels.
The app publishes a known opaque pattern, receives pointer motion without an
application redraw, publishes one scroll patch, and checks its resize and close
events. The runner captures windowed, fullscreen, pointer, overlay, dismissed,
scrolled, restored, and closed states. It checks full-frame colors and the exact
scroll rectangle, plus parity between the two backends outside two fixed cursor
rectangles. The strict mode requires an actual compositor promotion marker in
VirtIO and forbids that marker in Bochs.

Use `--characterize` to collect the same parity/interaction evidence when direct
promotion cannot be reached. A characterization pass is not P3 acceptance.
Existing diagnostics log the first promotion but do not expose per-phase GPU
transfers, guest copies, or a zero-compositor-repaint counter. This fixture
does not derive any of those from pixel parity or from the client's no-redraw
witness. Overlay pixels are checked; a second promotion or exact demotion
transition is unmeasured. Keep these gates open until separately observed.
No numerical performance, physical display, or 3D claims follow from the scene.
