# VirtIO-GPU same-active-backing fixture

This opt-in low-level QEMU TCG fixture exercises a partial transfer without
changing the active resource or writing into an active backing. It does not
exercise retention of a direct-scanned client buffer by the DWM compositor.
The ordinary SDK's published-buffer lifetime remains unchanged.

1. Transfer a complete solid resource A and wait for its display fence.
2. Select a different solid resource B, wait for that fence, and confirm B's
   exact pixels before touching A. Modify only a rectangle in the now inactive
   A after the earlier transfers and B's scanout selection have completed.
3. Select A again, using a control transfer outside the changed rectangle.
   QEMU should show the old host image of A. Do not write to A again.
4. Submit the changed rectangle on the still-active A and wait for its fence.
   Only that rectangle may differ in the next screenshot. Close both mappings
   and the display lease, retaining the existing last-reader PMM check.

The guest pauses at each fence-complete stage. The supported QEMU harness
captures one PPM and sends a distinct acknowledgement key before guest work
continues. The verifier compares every pixel of all four images. QEMU trace
anchors tie the successful captures to the 2D command windows. The final
window must contain one transfer followed by the expected flush rectangle
on the same resource as the control window, with no `SET_SCANOUT`. Trace
records alone do not measure transfer bytes, DMA, or hardware timing.

```sh
python3 tools/test_gpu_same_backing_host.py
python3 tools/test_gpu_same_backing.py --iso build/microkernel.iso \
  --output build/gpu-same-backing-run
python3 tools/test_gpu_same_backing.py --verify-only build/gpu-same-backing-run/virtio
```

The ISO must be the full terminal smoke profile with the rebuilt
`gpu_scanout_test` executable. Omit `--iso` to build it with the harness.
The usual [GPU scanout suite](../../tools/gpu_scanout_markers.json) still runs
without fixture arguments. The trace helper is shared with the separate
[1080p DWM scanout scene](dwm-scanout-scene.md).

## Share one private image across the two G2 scenarios

To avoid a second image build, the low-level runner can reuse a supplied
**private** SDK terminal DWM ISO. Prepare its regular 1080p DWM scene overlay
with `test_dwm_scanout_scene.py --prepare-only --scanout-diagnostics`, add the
exact native low-level ELF at `/app/gpu_scanout_test`, and pack once with
`build_iso("limine_sdk_terminal.conf", overlay=overlay, profile="dwm")`.
The ordinary release DWM ISO must not contain either test app.

```sh
python3 tools/test_dwm_scanout_scene.py --iso "$iso" --accel tcg   --scanout-diagnostics --host-gpu-trace --workdir "$workdir/desktop"
python3 tools/test_gpu_same_backing.py --iso "$iso"   --private-dwm "$iso_sha256" "$gpu_test_elf_sha256" --output "$workdir/low-level"
```

The opt-in path inspects the supplied ISO before boot. It checks the input
hash, exact SDK terminal Limine config, exact low-level static ELF hash,
both private fixture apps, and the stock DWM app/service/runtime contract
apart from those two apps. The separate low-level UEFI boot must report the
same ISO, the normal 1920×1080 VirtIO-VGA device, four guest CPUs and all
its existing fixture markers. Replay uses that run's saved inspection
receipt and the two supplied hashes; without the ISO it does not re-extract
it. The default standalone full terminal mode is unchanged. The high-level
and low-level evidence remain separate even when they share an image.

## 22 December 2026 native capture

A third UEFI/TCG boot of the same private DWM image ran only this low-level
fixture. All four complete screenshots matched. Resource `0x2` stayed active
from the control to the dirty patch, the latter flushed `[800,400,160,100]`
with zero `SET_SCANOUT` commands, and the alternate resource was `0x3`.
The guest last-reader retirement check passed, and the app exited with code 0
and clean VFS handles. The host trace parser correction was replayed on the
same untouched capture data. This neither exercises retained-direct DWM
backing nor measures host transfer bytes, completion, or physical scanout.
