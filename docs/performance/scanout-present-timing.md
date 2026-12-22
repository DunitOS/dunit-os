# Guest display-call timing in the P3 scanout scene

With `tools/test_dwm_scanout_scene.py --scanout-diagnostics`, the compositor
records the sum and coverage of its successful display-call durations. It uses
the existing monotonic timestamps surrounding the calls; the optional
diagnostic adds no clock calls or logs when disabled. It adds no new requests
to either display backend.

`guest_present_call_timing` separates the recorded interval, the overlay
phase, and the VirtIO cursor-only and scroll-submission phases when present.
Each scope reports accepted calls, how many had usable timestamps and the
sum of the measured intervals. A missed or backwards stamp is not recorded
as a zero-cost call; incomplete coverage is reported explicitly. A measured
zero can be a duration below the guest clock resolution. Previous receipts
remain verifiable but report the timing unmeasured.

This is guest elapsed time at the display-call boundary, including the
compositor's observed wait for return and surrounding bookkeeping. It is not exclusive guest CPU time,
host DMA/copy volume, or physical scanout latency. Keep the existing logical
rectangle and pixel oracles separate; neither can certify timing. Partial
coverage cannot establish a full phase total. No qemu/host speed budget is
introduced here.

Host regression: `python3 tools/test_scanout_scene_work_host.py` and
`python3 tools/test_dwm_scanout_scene_host.py`. The latter retains the existing
pixel and backing invariants. Use the supported DWM scene with the same ISO
for fresh VirtIO-GPU and Bochs evidence. Do not mix TCG and KVM or treat
characterization as a pass for an unobserved fast path.

On 22 December 2026 the full 1920×1080 diagnostic scene passed in QEMU TCG
for Bochs and VirtIO-VGA using one ISO. All eight non-cursor frame captures
were identical across backends. VirtIO promoted, demoted and re-promoted;
its pointer-only interval recorded 21 cursor updates, zero compositor paints
and zero present calls. The measured-call coverage was 20/20 for the Bochs
overlay, 21/21 for the VirtIO overlay and 1/1 for scroll submission. Scroll
used replaced backing and a real full transfer. Retained same-backing partial
transfer, host DMA accounting and physical display timing remain unqualified.

## Compositor legacy-presentation bytes

The same private diagnostic records three cumulative byte counters. They use
the existing scene-report boundaries and add no clock reads or serial lines:

| Counter | Source and scope |
| --- | --- |
| `compositor_repack_copy_bytes` | Bytes copied from the compositor back buffer into the contiguous damage-present scratch rows. A failed subsequent display call does not undo this copy. |
| `legacy_requested_payload_bytes` | Pixel bytes supplied to `fb_present`, including unsuccessful calls. Full contiguous frames use this path without a repack. |
| `legacy_accepted_requested_payload_bytes` | Requested bytes for successful `fb_present` calls. This is a portion of the requested payload, not a second copy count. |

Shared/direct submissions do not contribute to these legacy counters. A shared
partial present that fails and then uses the legacy path counts only the actual
legacy attempt. The trace checks byte alignment, call/acceptance counts and
monotonicity. Overflow makes the diagnostic fail rather than report a saturated
measurement. `guest_legacy_present_copy` in the scene report uses the same
recorded-window, overlay, pointer-only and scroll-submission boundaries as the
call timing. Existing receipts without the counters report them as unmeasured,
not as zero. The end of the recorded window is the last work report, not the
last client lifetime event.

These counters do not cover every guest copy, including composition texture
copies, allocator relocation, or kernel staging. They do not measure display
completion, QEMU transfer bytes, or real DMA. In particular a resource flush
rectangle cannot supply a missing host transfer size. Only a fresh diagnostic
scene with these fields can provide measured values.
