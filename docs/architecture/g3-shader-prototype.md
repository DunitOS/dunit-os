# G3: compositor optics experiment and proposed native boundary

**Status: narrow G3 bring-up, experimental.** By default DunitOS still
composites desktop effects on the CPU. Host GLES optics and the native
VirtIO-GPU 3D fixed shader are distinct implementations. The private
`private-g3-glass` WM feature uses a bounded GPU tile only when supported;
the test does not qualify full compositor acceleration. Production policy,
gui-v1 and application APIs remain unchanged.

## Reproduce the shader run

On a Linux host with Python 3, EGL supporting MESA_platform_surfaceless,
OpenGL ES 3, and Pillow for PNG capture:

```sh
python3 tools/g3_gl/probe.py --test-only
python3 tools/g3_gl/probe.py --input guest-screenshot.ppm --size 1920x1080 \
    --frames 120 --output g3-host-overlay.png
```

The Python driver uses the real host GLES API. The renderer compiles and
links the vertex/fragment programs in `runtime/dunit-render/shaders/g3`.
It uploads one opaque RGBA8 scene, then reuses three RGBA8 targets. Seven
moving test layers use rounded SDF geometry, a filtered screen-space
backdrop, Snell refraction, Fresnel reflection, dispersion and a pointer
glint. They aren't seven native apps or the contents of real guest widgets.
Backdrops for overlapping layers are frozen **after** lower layers draw;
only their clipped sampling footprint is copied. A layer that cannot sample
any lower layer reads the immutable scene directly. No shader samples a
texture attached to its current draw framebuffer. Pixel readback
edge checks, blur, refraction, pointer response, z-order, negative positions,
corner masking, movement, bounds and deterministic rerenders are validated
on actual readbacks. Twelve seeded overlapping scenes also compare the
ROI optimization byte-for-byte against always snapshotting.

The shader is an alternative screen-space model, not an identical port of
the integer native CPU filter or Apple's renderer. The benchmark excludes
initial texture upload, compilation, readback and physical display presentation.
It times host submission through glFinish, **not** shader dispatch alone.
Renderer identity, p50, p95, frame count above 16.67 ms and frame hashes are
written as JSON. llvmpipe/softpipe/SwiftShader are explicitly software. On
unrecognized renderers, check the device, driver and display independently.

Measured on the available **llvmpipe LLVM 19.1.7 (256 bits), Mesa 25.0.7,
OpenGL ES 3.2**, with no `/dev/dri`: 1080p, seven moving layers, ten warmup
and 120 measured frames, median **24.505 ms**, p95 **64.835 ms**, 91/120
over the 60-Hz frame budget. Final RGBA SHA-256
`641ebb748a2106f4a979826f0146db8f5d90a7f2b3f4075ea2566662e7cc938b`.
This is **not** a GPU hardware, native-guest, vsync or sustained 60-FPS result.

The recovered duplicate capture over a saved native screenshot measured
29.944 ms median and 49.756 ms p95, 112/120 over 16.67 ms (same software
renderer, no upload/readback/present, different frame bytes). These are host
prototype results, not native guest benchmark values.

## First approved native slice

ABI 119 `DisplayGpuOp` exposes only synchronous, lease-gated fixed
operations. QUERY and CANARY report/qualify small private 3D images (up
to 64×64), a terminal fenced clear and exact pixel readback. GLASS_QUERY
and GLASS report/process a bounded private 127×127 tile. The fixed Glass
packet is copied once, validates exact dimensions/optics/reserved fields
and total length against the existing 64 KiB user-copy cap. The driver
stages opaque XRGB and keeps all GPU resources private; successful
submission/fenced readback replaces the caller's own pixels only after
completion. Unprivileged clients have no arbitrary command or shader
interface. No externally pending resource or asynchronous fence is
exposed by this first synchronous slice.

The default kernel does **not** negotiate the VirGL feature or issue
capset queries, even if a GL-capable device advertises them. Explicitly
build the kernel with `--features private-g3-virgl` and the compositor
with `--features private-g3-glass` (includes `private-g3-probe`) for a
limited experiment. `g3-reset-fixture` is a private kernel-only fault
test and implies the experimental VirGL feature. This is intentionally
not a production boot default. The probe checks unauthorised
pre-lease query and malformed extent, GPU-verified colors, fixed-shader
tile corner preservation and interior pixel change. It also measures
synchronous shader submit plus readback on the small test tile.

The optional compositor route only considers complete, visible small
cards wholly inside the framebuffer with supported material properties.
It does not tile/clip a large card or pretend to sample an external
backdrop halo. The shader clamps sampling at the private tile edge and
produces approximate bevel reflection before normal WM tint/glint;
it is not pixel-identical to CPU glass nor Apple's renderer. Unsupported
ordinary effects take the existing CPU path. Real hardware execution,
device-loss recovery on physical machines, and 60-Hz desktop throughput
are separate qualification gates. Successful fence readback is not
presentation time.

## Native guest evidence (2026-12-26)

A private DWM image built with the additive ABI and opt-in G3 compositor
was booted in QEMU TCG with `virtio-vga-gl`, using host Mesa llvmpipe
(OpenGL software rasterizer). The native `gui_server` denied a pre-lease
request and rejected an out-of-range extent; two fully fenced 16×16
canaries returned exact pixels; the actual native 48×48 fixed shader
verified untouched rounded corners and changed interior, hash
`71fb03b102f6eabf`. Host trace records 3D resource creation, context
attachment, command submission (2736 bytes), transfer-from-host-3D and
context retirement. The real compositor logged completion of the 112×96
small card before desktop-ready. Other cards and full frames remain CPU.
The first run timed synchronous 48×48 submit-plus-readback at **201.261 ms**
and 112×96 card at **206.817 ms**. A concurrent-load run measured
416.440 ms and 1132.836 ms respectively. These are isolated operations,
**not composited frame intervals or physical GPU FPS**. Recreating
textures/context per card and synchronously transferring pixels is an
expensive experiment, so it remains opt-in.

The QEMU SDL GL scanout has no QMP software display surface: an attempted
`screendump` returned "no surface". This capture failure is distinguished
from verified guest rendering. A later clean marker-only GL harness
completed successfully (all seven assertions), and actual native
1920×1080 display pixels were captured from the nonzero rendered FBO
before SDL swap. Only vertical row orientation was converted. That
run reported 48×48 at 256.972 ms and the actual 112×96 card at 188.944 ms.
An independent native VirtIO 2D boot
(using the same G3-enabled WM and private desktop profile) succeeded in
the official test harness with real 1920×1080 screenshot and all six
required markers. G3 QUERY returned `EOPNOTSUPP (-95)`; CPU effects and
shared scanout presented the full desktop with no device loss. This verifies
ordinary unsupported fallback, not physical-GPU fault recovery.

**Open P1 — injected device loss is not reliably recoverable on this
QEMU GL backend.** The private fault fixture injects reset after a fenced
desktop tile has completed, while an active shared scanout and hardware
cursor exist. Reset acknowledgement gates all ring reuse and DMA pin
retirement. In one run, 2D scanout was restored and subsequent 2D transfers
and app resize occurred. A separate clean run reproduced a real failure:
the host reported that GL version query returned no result; trace showed
create/attach/set-scanout/transfer/flush for the recreated 2D image
without the required completion fence. Driver quarantined it again and
GUI presentation failed closed. Do not retry unacknowledged DMA, report
success on an unfenced flush, or promise post-loss continuity. Ordinary
unsupported-device fallback is verified; reliable reset recovery and a
usable independent display fallback remain qualification blockers. G3
stays opt-in, not a production default.

## Future asynchronous/persistent native contract (design proposal)

The existing `gui_server` owns the active display lease. Keep clients on
`gui-v1`; do not add GLES calls to applications or a Linux DRM compatibility
layer. The following is a possible versioned extension to the approved
additive ABI, with no GUI wire, filesystem or format change and no new rights bit:

```c
/* Initial synchronous subset uses 119; these persistent operations remain proposed. */
int64_t DisplayGpuOp(uint32_t op, const void *request, size_t request_bytes);
/* Each operation starts with a fixed-width little-endian v1 prefix: */
struct G3Header { uint16_t version, size; uint32_t reserved; };
```

- **Authority and ownership.** Check the caller's current display-master
  lease (`RIGHT_DISPLAY_MASTER`, bit 5), not just an old PID or cached handle.
  Namespace resource tokens by lease generation plus non-reused slot generation;
  fence identities bind the lease/device generation. Exec, close, owner death,
  reset or mode change invalidates the appropriate epoch. Do not send guest
  pointers, device addresses, arbitrary shaders, shader binaries or raw VirGL
  command streams from callers. The trusted userspace compositor chooses geometry,
  effects, timing, layout and theme. The driver accepts only a small reviewed
  render-pass vocabulary lowered to a fixed bounded backend; it knows no
  widgets/windows/application identities.
- **QUERY** returns feature bits, backend, pixel formats, coordinate convention,
  max extent/layers/bytes/ops/in-flight and supported operations. Unsupported
  devices return EOPNOTSUPP and keep the existing software/2D path.
- **IMPORT_READ** accepts a shared handle with read authority, checked dimensions,
  aligned pitch and buffer length including stride and page padding. Pin the
  actual backing for the bounded lifetime. Imported resources are source-only.
  No DMA addresses are accepted from userspace. Other processes must not be
  able to write that source during use if frame immutability is promised;
  require a sealed/owned compositor snapshot or stage a private copy. A bare
  pin is not a content lock. Keep stable shared-object identity to reject input
  and output aliasing even through distinct handles.
- **ALLOC_TRANSIENT** allocates only private writable device images, charged by
  actual backing + aligned pitch/pages/driver scratch. Make uninitialized
  contents unreadable; require full CLEAR (or tracked initialized regions)
  before sampling or presenting. No client-visible readback at this boundary.
  **RELEASE** drops the logical slot immediately, retaining and charging memory
  pinned for pending device work until a definitive fence or reset ACK.
- **SUBMIT** copies one fixed-width v1 request and its complete pass list into
  kernel memory once, verifies version, exact lengths/reserved-zero, handles,
  ownership, monotonic dependencies, dimensions, signed clipping, arithmetic,
  initialized coverage, halo reach, aliases and bandwidth/work limits.
  Recheck epoch and reserve resources, pins, completion/result FD and command
  space together before any irreversible dispatch. Publish no partial batch.
  Return an FD directly (avoid post-dispatch copyout for SUBMIT). If a
  result transfer can fail on any other path, keep kernel ownership/cleanup
  of all accepted work; never unpin in-flight DMA on syscall failure.
- **Limits to start, not a supported-mode promise:** 32 resource slots,
  64 MiB total, 64 operations, 3 batches in flight. Add a total shader
  work budget in pixels × samples × passes, not just an instruction count.
  Pending retirement and internal halos count against the same caps. Three
  4K RGBA8 backing images alone already exceed 64 MiB. Bounds checks and
  format/channel order are explicit: XRGB8888 imported according to Dunit's
  LE byte order; opaque RGB for v1. Specify texel centers, top-left guest
  coordinates, destination clip, sRGB-vs-linear interpolation; never infer
  premultiplied-alpha semantics from a texture name.
- **Completion:** a new close-on-exec completion FD with poll/WaitSet readiness
  and explicit terminal status (Pending, Success, DeviceLost, Canceled), rather
  than reporting success through today's boolean display fence. GPU execution
  completion is not scanout acceptance and neither is a vblank timestamp.
  Any uncertain submission, timeout or lost device quarantines DMA resources;
  retire only after a definitive completion or reset acknowledgement. Refuse
  new work while resetting. If recovery fails, keep hardware disabled and use
  CPU fallback. Epoch invalidation prevents stale completions from a previous
  owner being delivered to a new one.
- **Transport:** negotiate VIRGL only on supported devices after capset/device
  checks; separate device, context, resource and submit-fence lifetimes.
  Bind only driver-reviewed backend programs and well-typed transient
  resources. Compare QEMU with VirGL available, QEMU 2D only and software
  fallback. A 3D-capable QEMU model backed by llvmpipe still isn't hardware.
- **Release criteria:** pure checked request/command validator and reference
  raster oracles; fake backend failure at allocation, submit, fence, retire
  and reset; native non-owner, rights, owner-death, modeset, reacquisition
  and unsupported fallback checks. Capture actual guest windows with multiple
  overlapping effects and animations at 1080p, on a named GPU/driver, measuring
  vblank/present intervals, delayed fences and dropped frames over sustained
  load. Keep the CPU fallback until matching output and recovery are proven.

References: [Khronos surfaceless EGL](https://registry.khronos.org/EGL/extensions/MESA/EGL_MESA_platform_surfaceless.txt),
[Mesa llvmpipe](https://docs.mesa3d.org/drivers/llvmpipe.html),
[QEMU VirtIO GPU backends](https://www.qemu.org/docs/master/system/devices/virtio/virtio-gpu.html).

## Independent G3 device-loss qualification

The G3 master operation always returns the original device-loss error to the
shader caller. A reset acknowledgement is required before retiring any shared
scanout pin. The published framebuffer is replaced only by a qualified
recovered scanout; if reset or recovery cannot be verified it is withdrawn
instead of allowing CPU copies into quarantined DMA memory.

The narrow legacy VGA candidate exists only in an explicit G3 kernel. During
boot, before admitting the VirtIO function, the unique VGA-class function must
be the selected VirtIO GPU (not standalone GPU PCI or an unrelated VGA).
Its measured BAR0 must exactly back the supervisor-writable, 32-bit boot
framebuffer with the same tightly packed DISPI geometry; the actual kernel
page tables are checked, not an assumed HHDM arithmetic alias. Recovery after
acknowledged reset/slot retirement requires the same fixed geometry and
unchanged aperture, disables and verifies the PCI bus-master bit, programs
legacy VGA, checks its registers and rechecks VirtIO status zero. It never
submits another VirGL or VirtIO command on that retired transport. If no such
independent aperture qualified, the existing one-shot fenced 2D restore is
still the only candidate. Failure leaves framebuffer unavailable and DMA
quarantined. No new resource, shader, pointer or command ABI is exposed.

Legacy recovery rejects new shared presents/cursor requests with EOPNOTSUPP;
only actually completed older fence sequences remain successful. The native
WM uses its mapped shared allocation only as a CPU back buffer, makes a full
legacy blit on the first shared-unsupported frame, then retires cached GPU
scanout/cursor state and redraws with software cursor. It does not treat an
unpresentable frame as successful or assume partial damage coverage on new
backing.

The private `gpu_scanout_test g3-recovery` fixture exercises actual G3 shader
pixels, a live fenced shared scanout and cursor, the opt-in fault injection,
original EIO with unchanged shader input, revoked new DMA/cursor operations,
full CPU frame and exact patch, old fence completion and frame reclamation
while the display lease remains held. `g3-default` verifies the capability
remains unavailable and ordinary CPU presentation still works. This is a
mechanism fixture; only a separate full native DWM replay can qualify the
complete compositor's post-loss continuity, and no physical-GPU or FPS claim
follows from llvmpipe/QEMU TCG.

**Measured native mechanism gate:** with QEMU 10.0.13 packaged
`virtio-vga-gl`, virglrenderer 1.1 and SDL offscreen Mesa software rendering,
three independent BIOS boots of the private fault image passed the official
harness. Each had five actual 3D resource creates, three command submissions
and three host-to-guest 3D readbacks, an acknowledged reset of a live shared
scanout/cursor, verified independent VGA recovery, retired old DMA backing
while the lease remained held, and no new GPU command or cursor submission
following the final context-destroy fence/reset. The real QMP VGA framebuffer
became available again: 1024×768 RGB, exact full CPU fill and 80×56 patch in
all three captures, zero byte mismatches, RGB SHA-256
`1faca84987dffc2ce709f5b77000c5142c968c5b467ed5ca5dad76dd4bd3065d`.
The default feature-disabled kernel booted the same GL-capable device and
successfully presented CPU pixels with zero 3D creates/submits/readbacks.
Private-feature WM compiled (`cargo check`), but a complete native DWM replay
and non-VGA/differing-geometry/physical GPU recovery remain unqualified. The
old direct 2D VirGL reset issue above remains historical evidence and a blocker
where this independent VGA aperture cannot be established.

**Shared split-ring / Rust HAL integration gate:** the same bounded operations
and independent recovery were replayed on the integrated Rust HAL kernel.
Control, cursor and shared backing use the existing split-ring publication,
completion identity, acquire/release and DMA quarantine helper, with the
device-reported used length checked before interpreting responses. Both queues
must be idle before G3 writes the shared command page. The 12 GPU mechanism
host tests passed (including malformed used lengths and pending-cursor scratch
ownership). The private BIOS GL fault fixture and default same-device fixture
both passed again, with 5 creates / 3 submissions / 3 readbacks versus 0 / 0 / 0
respectively. Recovered QMP pixels match the RGB SHA above byte-for-byte, and
the trace contains no post-reset command. The exact WM base
`17f86c9165fdd39f2a41621fda75cffad9996f42` compiled with private G3 glass enabled
on this OS source; the ordinary AArch64 kernel also built and linked, without
claiming ARM GPU execution. Normal kernels and WM remain feature-disabled.

**Native desktop recovery scene gate:** exact WM 17f86 plus the private G3 and
recovery delta was built as a native ELF and run by the real init service in
a bounded private desktop scene. A first relative-pointer boot rendered the
actual 112×96 desktop card with the fixed shader; software cursor policy
correctly prevented fault injection. In the qualifying boot a real xHCI USB
absolute pointer activated the hardware cursor and shared scanout. Six 3D
creates, four command submissions and four 3D readbacks (including the real
112×96 card) preceded its final fenced context destroy and injected reset.
Independent VGA recovery and the actual compositor's successful full legacy
present were observed. No commands were sent to the retired GPU afterward.

The recovered desktop accepted pointer motion, displayed the software
cursor, launched the real SDK Calculator by clicking the native widget,
displayed typed `78`, switched away to workspace 2 and restored the exact
client pixels on workspace 1. Four actual 1024×768 QMP captures from this
fault run matched the ordinary feature-disabled standard-VGA desktop's
same four captures byte for byte except changing RAM/process/clock text in
the system tray. In particular the entire 742-row desktop body, including
the Liquid Glass card, app pixels and cursor, had zero byte discrepancies.
The default WM/kernel replay on the same GL-capable VirtIO device also
passed with active 2D shared scanout/cursor and zero 3D create/submit/readback.

These are three successful native harness runs with a private Minimal
overlay containing only the real init, compositor, shared peer and SDK
Calculator/Terminal plus the production font, Breeze icons and SVG
wallpaper. This establishes post-loss native desktop continuity for the
qualified 1024×768 scene, not full shipping desktop matrix coverage,
arbitrary GPU recovery, physical acceleration, or compositor FPS.
