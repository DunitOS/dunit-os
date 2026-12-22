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
Without the optional work diagnostics below, only the first promotion is logged.
The original scene alone does not expose per-phase GPU
transfers, guest copies, or a zero-compositor-repaint counter. This fixture
does not derive any of those from pixel parity or from the client's no-redraw
witness. Overlay pixels are checked; a second promotion or exact demotion
transition is unmeasured in that mode. Keep these gates open until separately observed.
No numerical performance, physical display, or 3D claims follow from the scene.

## Optional compositor-work evidence

Use `--scanout-diagnostics` to opt in on this fixture only. It imports the
normally disabled `[diagnostics] scanout_scene = true` setting and reports
bounded `[SCANOUT-WORK]` aggregates. Existing tests and images do not turn it
on. Host-only checks: `python3 tools/test_scanout_scene_work_host.py`.

The cursor-only window starts after the first observed direct scanout and
ends **before** work for the overlay-opening frame. The stricter oracle requires
the existing client-delivery witness inside this window, at least one successful
cursor update, and zero compositor paints and present attempts there. It also
checks an actual demotion and re-promotion and validates one accepted scroll
update against the observed backing relation. Each accepted direct present
reports only `initial`, `replaced`, or `same`, not object identities. The normal
SDK's `Window` draws into unpublished storage and waits for the old buffer's
release. This fixture retires its 800×600 backing on entry to fullscreen, so its
first scroll can select a new backing even though it requests a 160×100 dirty
rectangle. A measured replacement must request a full 1920×1080 transfer; a
measured retained backing must request exactly the 160×100 patch. A verified
replacement qualifies this ordinary SDK scene, but the report keeps
`same_backing_partial` explicitly open. A full transfer on a retained backing
does not satisfy that check.

The untouched eight-frame pixel comparison remains mandatory. On Bochs the
same pixel oracle runs, with an additional unmasked check that the same
software-cursor sprite moved between both anchors.

The area is the compositor's logical rectangle accepted by the guest display
call. It is not a measurement of host DMA bytes, copies, scanout time, or
physical display performance. `--characterize --scanout-diagnostics` retains
valid evidence on unmet fast-path gates and marks them open. Missing overlay
paint/publication evidence, impossible scanout transitions, or hardware/direct
activity in Bochs still fails in either mode. `--verify-only --scanout-diagnostics` checks saved logs
without invoking a guest. Normal unswitched mode still verifies older receipts.

The diagnostic replay also requires the stored marker budgets to have passed
and the two recorded DWM image sizes to agree. Each lane needs ordered fixture
witnesses, the named app's clean exit, one matching kernel exit/wait and
compositor reap, and zero remaining clients. The closed-state screenshot
still has to pass the pixel oracle. This verifies the scene client's cleanup,
not retirement of the last DMA reader. That remains a separate low-level
check in [the GPU scanout suite](../../tools/gpu_scanout_markers.json).

Earlier diagnostic receipts do not record backing relations. They remain
usable with the original pixel oracle but cannot be used to infer which
transfer branch ran. This fixture does not write an in-flight/direct front
buffer or try to force a retained backing.

## Software damage planner allocation check

The compositor retains window-order, surface, update and copy scratch between
frames. A complete plan borrows the copy buffer; a rejected update clears any
copies accumulated before falling back to full composition. The scratch buffers
retain capacity from the largest observed scene, including allocation growth
rounding; the number of entries follows visible windows and updates. This
removes repeated allocations for these buffers, not all compositor allocations.
Clip, occlusion, opacity and cursor checks are unchanged.

The host damage and cursor regression tests checked unchanged copy bounds,
XRGB pixels, and fallback that cannot leave stale copies. In a separate counted
audit of 10,000 identical warmed plans (12 uncovered 64×32 updates, 24,576
pixels each), allocation and reallocation calls dropped from 30,000 to zero;
the source and destination rectangles matched the baseline. This counts only
planner calls, not the surrounding compositor.

Seven alternating pairs of the existing release `raster_bench` on one cloud
logical CPU measured the accepted workload at a pooled 0.264 → 0.181 µs per
plan (five of seven paired medians improved). The rejected/occluded control
stayed at 0.014 µs pooled. The accepted trial ranges overlap and the machine
was shared; the allocation count is the stronger result. This is host planner
time, not compositor frame time, guest copies, DMA bytes, or hardware display
performance. [Raw pairs and provenance](damage-planning-2026-12-22.json)
