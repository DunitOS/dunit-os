# Dunit graphics development image

This x86_64 experiment follows [R4](../../DUNIT_OS_MASTER_ROADMAP.md). It
keeps the existing scanout backend and the gui-v1 buffer ownership protocol.
Only the device identification code is part of an ordinary kernel build.
The libraries and probes below are explicit additions to a developer image.
There is no GPU command submission driver, vendor ICD, GLX/EGL or Vulkan WSI
in this image. Keep the legacy Mesa build confined to trusted test input.

## Build and verify

Start in a recursive checkout of dunit-os. Use Python 3.12+, GCC, GNU Make,
binutils, patch, curl and the ordinary Dunit x86_64 image build prerequisites.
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

For a second run with kernel diagnostics, use `--config limine_test_terminal.conf`
and `--cpus 1`. The two-CPU diagnostics intentionally fault a task in
[remote_stop_smoke](../../kernel/src/process/remote_stop_smoke.rs). This
graphics suite forbids every user fault from power-on. Keep the two-CPU
graphics run on the ordinary Minimal boot configuration.

Check the complete serial log in the harness work directory. Both application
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
corrects a scalar helper parameter declaration to match its single-float use.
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

### Vulkan

The patched [Khronos loader](https://github.com/KhronosGroup/Vulkan-Loader/tree/v1.4.309)
uses the matching Vulkan-Headers, Dunit musl shared objects, secure_getenv,
and system search roots /system/share, /system/etc and /system/etc/xdg.
It uses the Unix platform interface without Linux device sorting, procfs
executable lookup or a window-system extension. The build uses C dispatch
without assembly trampolines for unknown extensions. Link the client with
`-l:libvulkan.so.1` from the same directory as OSMesa.

The [probe](../../userspace/ctests/graphics_vk.c) distinguishes two outcomes.

* With --expect-no-icd, the fixture requires VK_ERROR_INCOMPATIBLE_DRIVER
  from vkCreateInstance. The version reported is the loader's version.
* In ordinary mode it requires a device, logical queue, a 4096-byte transfer,
  a host visibility barrier, a completed fence and exact readback. This is
  the test to run once a native ICD is installed under /system/share/vulkan/icd.d
  with its matching native libraries. No Linux driver binaries go into Dunit.

On a Linux host an independent reference run builds the same patched loader
against the host libc. Pass the path to an installed Vulkan ICD manifest.
This checks both absent-driver handling and a real submission. For example:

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
  Newer wildcard matches still need actual IP discovery.
* Intel uses the leaf PCI ID groups from the shared i915 definitions.
  A match alone does not select i915 versus Xe.
* NVIDIA uses Nouveau's PMC BOOT0 decoding, including legacy NV04/NV05
  and the default chipset switch through Ada. The upstream experimental
  enable-unsupported override is excluded. The optional kernel feature
  nouveau-boot0-probe reads a single register from an assigned, already
  enabled BAR0. It is off by default pending physical validation.

The next hardware work requires named devices and a reviewed Dunit contract
for GPU memory, queues, fences, interrupts and recovery. The planned open
Mesa paths are RADV for AMD, ANV for Intel, NVK for NVIDIA and potentially
Zink for desktop GL over a working Vulkan driver. Firmware requirements
depend on the actual generation.
