# Dunit graphics development image

This x86_64 experiment follows [R4](../../DUNIT_OS_MASTER_ROADMAP.md). It
keeps the existing scanout backend and the gui-v1 buffer ownership protocol.
The kernel includes read-only device discovery and shared scanout support.
The libraries and probes below are explicit additions to a developer image.
There is no GPU command submission driver, vendor ICD, GLX/EGL or Vulkan WSI
in this image. Keep the legacy Mesa build confined to trusted test input.

## Build and verify

Start in a recursive checkout of dunit-os. Use Python 3.12+, GCC, GNU Make,
binutils, patch, curl, glslangValidator, spirv-val and the ordinary Dunit
x86_64 image build prerequisites. The two shader tools come from
glslang-tools and spirv-tools on Debian.
The first command downloads three pinned archives into build/graphics-sources,
checks their SHA-256 digests, builds the native musl sysroot and produces
headers, versioned shared objects, test clients and license notices.
Omit --fetch for an offline graphics rebuild with a populated source cache.
Use an unused --output directory for each build. The overlay contains its own
matching libc and interpreter for Minimal.

```sh
python3 tools/graphics/build.py --fetch
python3 tools/qemu_test.py --build --image-profile minimal \
  --config limine_minimal.conf --initrd-overlay build/graphics/overlay \
  --markers-file tools/graphics/markers.json --accel tcg --cpus 2 --mem 1024M \
  --qmp-transport stdio --boot-timeout 120 --timeout 200 --cmd-timeout 45 --settle 3
```

Run the pixel checks below on the same Minimal ISO. Keep general kernel
diagnostics on their own image. The diagnostic boot needs additional
programs and assets. It intentionally faults tasks for VM protection tests,
while this graphics suite forbids every user fault from power-on.

Check the complete serial log in the harness work directory. All application
exit codes, pixel and missing-driver checks, cleanup and absence of unexpected
user faults matter. This image has no desktop session. Native window
presentation and the physical device paths need separate runs.
Musl may probe the unsupported brk syscall (1145307140) while allocating.
The Dunit fork maps that probe to ENOSYS. Preserve the diagnostics when
reporting the test results.

### Software OpenGL

[Mesa 7.7.1](https://archive.mesa3d.org/older-versions/7.x/7.7.1/) supplies the
classic C software rasterizer, GL API dispatcher and OSMesa frontend. This
historical version lets the existing Dunit C toolchain exercise the complete
path to CPU pixels without LLVM, a host renderer or a C++ runtime. The patch
corrects a scalar helper parameter declaration to match its single-float use
and aligns four transpose-matrix prototypes between gl.h and glext.h for
strict C builds with GL_GLEXT_PROTOTYPES.
The build excludes the Linux executable heap path and x86 assembly dispatch.

Include `dunit_gl.h` from build/graphics/include and link a dynamic Dunit
program against `-Lbuild/graphics/overlay/system/lib -l:libOSMesa.so.7`.
The helper accepts a tightly packed private XRGB8888 array with an exact pixel
count. For SDK integration use an unpublished Frame inside Window::try_draw
and propagate any failure before publication. A successful call finishes GL
work and destroys its context before returning. Do not retain frame pointers
or change the current context from the callback. Applications needing a
persistent context can use OSMesa directly on application-owned storage and
the SDK Window::present_pixels geometry check.

The [guest test](../../userspace/ctests/graphics_gl.c) draws overlapping
triangles with reversed depth order at two resolutions. It checks foreground
and background pixels, vertical orientation, channel order, guard words,
undersized-buffer rejection and context release. This measures a narrow
part of desktop GL. It supplies no modern OpenGL 4.x conformance evidence.

The [GLSL probe](../../userspace/ctests/graphics_glsl.c) compiles and links
GLSL 1.20 vertex and fragment shaders. It draws a VBO-backed strip into a
texture attachment, samples that texture in the second pass and checks
all 1024 pixels of the top-down result.

### DisplayMaster presentation

For single-threaded terminal applications that can exclusively own the
display, define _GNU_SOURCE and include dunit_gl_display.h. Start with a
zero-initialized object and open a fixed mode with two to four shared
buffers. Open makes a persistent GL context current. Submit only completed
frames, then draw into the newly selected back buffer. State, programs and
textures survive swaps. Always close on the same thread, including after
an error. Never hold pointers to an active buffer. Ordinary desktop windows
continue to use the SDK and the compositor's frame protocol.

```c
#define _GNU_SOURCE
#include <dunit_gl_display.h>

int main(void) {
    DunitGlDisplay screen = {0};
    if (dunit_gl_display_open(&screen, 2)) return 1;
    glClearColor(0, 0, 1, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    int status = dunit_gl_display_swap(&screen, NULL);
    if (!status) sleep(1);
    return dunit_gl_display_close(&screen) || status;
}
```

NULL requests a full frame. A damage rectangle is four uint32_t values
(x, y, width, height) in top-left pixel coordinates relative to the **same
buffer on its last use**. The first upload after eviction is always complete.
VirtIO waits for a display fence via poll and closes the descriptor.
EOPNOTSUPP selects the full framebuffer copy path. Device failures and fence
timeouts stop further swaps and destroy the context.

```sh
python3 tools/graphics/test_scanout.py --iso build/microkernel.iso
```

The [display client](../../userspace/ctests/graphics_scanout.c) holds each
completed frame until the host captures it over QMP. The test compares five
1024x768 screenshots per backend, byte for byte, on VirtIO and Bochs.
Four buffers force eviction from the kernel's three slots. A 61x43 update
on the returning first buffer must preserve its remaining pixels. Finally
the client reacquires the display with two buffers and tests a rejected GL
frame. The program requires the key acknowledgements sent by the harness.

The [common kernel code](../../kernel/src/drivers/display/scanout.rs)
tracks a bounded set of pinned resources and emits DMA segments covering
only visible bytes. Resource IDs and public fences cannot wrap. A failed
command retains its device references until successful retirement or a
confirmed reset. The optional VirtIO EDID query reads the first scanout's
base block and orders supported modes by the monitor preference without
changing the boot mode. This adapts Linux v6.12
[virtgpu_vq.c](https://github.com/torvalds/linux/blob/v6.12/drivers/gpu/drm/virtio/virtgpu_vq.c)
and [drm_edid.c](https://github.com/torvalds/linux/blob/v6.12/drivers/gpu/drm/drm_edid.c).
Unsupported timing descriptors leave the existing mode list intact.

### Vulkan

The patched [Khronos loader](https://github.com/KhronosGroup/Vulkan-Loader/tree/v1.4.309)
uses the matching Vulkan-Headers, Dunit musl shared objects, secure_getenv,
and system search roots /system/share, /system/etc and /system/etc/xdg.
It uses the Unix platform interface without Linux device sorting, procfs
executable lookup or a window-system extension. The build uses C dispatch
without assembly trampolines for unknown extensions. Link the client with
`-l:libvulkan.so.1` from the same directory as OSMesa.

The [probe](../../userspace/ctests/graphics_vk.c) has three modes.

* With --expect-no-icd, the fixture requires VK_ERROR_INCOMPATIBLE_DRIVER
  from vkCreateInstance. The version reported is the loader's version.
* In ordinary mode it requires a device, logical queue, a 4096-byte transfer,
  a host visibility barrier, a completed fence and exact readback. This is
  the test to run once a native ICD is installed under /system/share/vulkan/icd.d
  with its matching native libraries. No Linux driver binaries go into Dunit.
* With --render, it requires a graphics queue and follows the transfer with
  [an offscreen render pass](../../userspace/ctests/graphics_vk_render.c).
  The build compiles and validates both shaders as Vulkan 1.0 SPIR-V.
  The probe draws a red triangle over a blue BGRA8 attachment, copies it
  into the staging buffer and checks all 32x32 pixel centers after the fence.
  This requires a working ICD and does not create a window or swapchain.

On a Linux host an independent reference run builds the same patched loader
against the host libc. Pass the path to an installed Vulkan ICD manifest.
The reference run checks absent-driver handling, a transfer and the triangle.
For example, use the following command with Mesa Lavapipe.

```sh
python3 tools/graphics/test_loader_host.py /usr/share/vulkan/icd.d/lvp_icd.json
```

### Device identification

The [kernel module](../../kernel/src/drivers/display/drm/mod.rs) uses the
existing PCI snapshot at display initialization. It leaves the Limine, Bochs
and VirtIO-GPU paths in control. A reported name does not authorize hardware
access or imply acceleration. The source pin is Linux v6.12. The generated
file contains the upstream notices. Reproduce the input set from the repository
root with the following commands.

```sh
mkdir -p build/linux-gpu
for file in drivers/gpu/drm/amd/amdgpu/amdgpu_drv.c \
  include/drm/intel/i915_pciids.h drivers/gpu/drm/nouveau/nvkm/engine/device/base.c
do
  curl -fsSL "https://raw.githubusercontent.com/torvalds/linux/v6.12/$file" \
    -o "build/linux-gpu/${file##*/}"
done
python3 tools/graphics/linux_ids.py build/linux-gpu --check
rustc --edition 2021 --test kernel/src/drivers/display/drm/mod.rs -o build/drm-tests
build/drm-tests
```

* AMD uses explicit amdgpu IDs and the legacy Radeon exclusion list.
  The [AMD probe](../../kernel/src/drivers/display/drm/amd.rs) follows
  Linux v6.12 amdgpu_bios.c, atombios.h and atomfirmware.h. It matches
  a checksum-checked ACPI VFCT copy by PCI location and IDs, bounds the
  ATOM data directory v2.1, and reads firmware v3 revision and display
  paths v1.4/v1.5. It never executes firmware. Display paths describe board wiring.
  Connection status requires a separate probe. Wildcard matches still require IP discovery.
* Intel uses the leaf PCI ID groups from the shared i915 definitions.
  The optional intel-gmdid-probe feature uses the Xe GMD_ID graphics
  register on integrated MTL, ARL and LNL at 00:02.0. It follows Linux v6.12
  xe/xe_pci.c and xe/regs/xe_gt_regs.h. Only exact known architecture and
  release pairs select an IP name. Keep the probe off on virtual functions.
* NVIDIA uses Nouveau's PMC BOOT0 decoding, including legacy NV04/NV05
  and the default chipset switch through Ada. The upstream experimental
  enable-unsupported override is excluded. The optional kernel feature
  nouveau-boot0-probe reads PMC BOOT0, plus BOOT1 for Turing and newer
  to exclude virtual GPUs. The table records the upstream GR, DISP, MMU,
  FIFO and GSP constructor names per chip. They identify implementation
  families only. No constructor is executed. Both register probes require
  assigned, already enabled BAR0 and are off by default pending physical
  validation. Validation of the three vendor paths uses host fixtures.

Hardware command submission requires named devices and a reviewed Dunit contract
for GPU memory, queues, fences, interrupts and recovery. The planned open
Mesa paths are RADV for AMD, ANV for Intel, NVK for NVIDIA and potentially
Zink for desktop GL over a working Vulkan driver. Firmware requirements
depend on the actual generation.
