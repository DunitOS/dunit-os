# G2 QEMU host GPU dispatch evidence

The optional host trace augments the strict two-backend DWM scene. The guest
still supplies pixel parity, its accepted logical transfer rectangle and
presentation-call timing. The QEMU text trace supplies an independent view
of VirtIO-GPU dispatches at the host device model. It is not enabled for
ordinary boots or ordinary scene runs.

Run the scene through the standard harness:

```sh
python3 tools/test_dwm_scanout_scene.py --accel tcg \
  --scanout-diagnostics --host-gpu-trace --workdir build/g2-qemu-host
```

The same ISO is reused across both lanes. Pass `--iso` for an existing scene
image that has the diagnostics overlay. Include `--host-gpu-trace` with
`--verify-only` to recheck the archived traces alongside the exact pixel and
guest marker oracles. Each lane retains the raw `qemu-gpu.trace` and its
selected event list. The report binds them to the shared scene image hash.

At both phase boundaries, the QEMU trace must have the expected screenshot
filename and a successful screenshot exit, not just a guest marker or a time
estimate. Between the fullscreen and pointer captures, VirtIO must show
distinct cursor positions without a traced transfer, flush or scanout command.
Between the dismissed and scrolled captures, one resource must have a
`TRANSFER_TO_HOST_2D` dispatch followed by a `RESOURCE_FLUSH` dispatch whose
rectangle agrees with the guest's accepted scroll rectangle. Bochs must not
show any VirtIO-GPU events. `--characterize` leaves absent command evidence
open; it does not excuse malformed captures or Bochs GPU activity.

QEMU 10.0.13 logs a resource ID but no rectangle for its 2D transfer tracepoint.
The visible rectangle is the **flush rectangle**, not a transferred byte
count. Dispatch matching neither proves command success by itself nor
attributes fence responses to a particular rectangle. This does not measure
DMA, physical completion, phase wall time or hardware raster performance,
and does not close the same-backing partial-transfer gate by itself.

## 22 December 2026 native capture

On source `eb5036976c68` plus the G2 candidate, one private SDK-terminal
DWM ISO (`b8e42fbe0c71c1d8746f513da46a01b42c807e770a85e18d8e497544df85293f`)
ran separate four-vCPU UEFI QEMU 10.0.13 TCG boots for Bochs and VirtIO-GPU.
Eight corresponding 1920×1080 frame pairs were exact outside the predeclared
cursor masks. Both runs observed successful client exit and matching PID
reap with zero clients left. The later installed-System v3 changes do not
alter these tested DWM and harness sources; the ISO remains identified by its
actual native source and hash, not a later rebuilt kernel.

In the VirtIO pointer-only window QEMU reported 21 distinct cursor positions,
zero transfers, flushes or scanout changes, and the guest reported zero paints
or presents. The scroll window contained one transfer followed by a full-frame
flush on resource `0x5` and one scanout selection. The scroll replaced the
backing; it does not qualify retained-direct DWM partial updates.

In the Bochs recorded window, 39,988 bytes were actually copied into the
compositor's scratch buffer; logical legacy payload requested and accepted
were each 207,399,988 bytes. The overlay window recorded no scratch repack and
174,182,400 requested/accepted payload bytes. The VirtIO path recorded no
legacy repack or payload in those scopes. These fields do not count total
guest copies or host transfer bytes, and elapsed guest calls do not measure
host completion.

The original parser rejected the harness's atomic temporary filenames. The
host-only correction checks the exact recorded screenshot action directory,
filename and order, unique temporary token and successful QMP exit. Both
strict host replays passed using the unchanged original captures, trace and
serial bytes. No subsequent guest boot was needed for this correction.
