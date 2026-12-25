# Dunit OS

![Dunit OS](assets/images/banner.png)

Dunit is an experimental operating system for x86_64 computers. It has a Rust
kernel, a C/NASM hardware layer, Limine BIOS/UEFI boot, a terminal and a userspace
desktop.

[Dunit-WM](https://github.com/DunitOS/Dunit-WM) includes the native compositor and desktop shell. The desktop includes Terminal, Files, Calculator, Settings and System Monitor. Panels,
apps, shortcuts and window rules use TOML; appearance uses DSS; Lua 5.5.1 workers
provide layouts, events, widgets and animations. Invalid reloads keep the
previous working desktop. Apps support text clipboard and scoped file transfers.

![Limine boot menu](assets/images/bootloader.gif)

![Terminal](assets/images/terminalmode.gif)

![Dunit-WM desktop](assets/images/dwm.gif)

Applications use the native Dunit ABI. The Rust SDK uses `no_std` + `alloc`.
Dunit musl supports static and dynamic C programs, and TinyCC runs on Dunit.
Root is currently MemFS populated from initrd, with persistent data on DunitFS
at `/persist`.

Application scheduling passed the 1/2/4/8-vCPU KVM matrix. Dunit-WM uses software
composition and can use VirtIO-GPU for 2D scanout in QEMU. Networking runs
through the userspace `netd` service with a reference E1000 driver. Audio and
general USB support remain open, and physical hardware qualification has its
own roadmap.

See the [DunitOS Wiki](https://github.com/DunitOS/dunit-os/wiki) for an ArchWiki-style comprehensive reference covering architecture, system calls, hardware drivers, DWM v2, SDK, porting guides, and troubleshooting. Additional documents include the [desktop manual](docs/architecture/desktop.md),
[SDK guide](docs/sdk/README.md) and [native ABI](abi/README.md).
The [technical roadmap](DUNIT_OS_TECHNICAL_ROADMAP.md),
[performance roadmap](DUNIT_OS_PERFORMANCE_ROADMAP.md),
[platform roadmap](DUNIT_OS_PLATFORM_ROADMAP.md) and
[bare-metal roadmap](DUNIT_OS_BARE_METAL_ROADMAP.md) track implementation and
remaining work. The [current-state review](docs/architecture/current-state.md)
records the earlier pre-SMP baseline. See the
[contributor guide](.github/CONTRIBUTING.md) for development and verification.

Dunit-WM is pinned at `userspace/system_apps/gui_server`; use a recursive checkout when building the OS. Existing `dwm` paths, configuration and guest interfaces remain compatible.

MIT. Bundled upstream code and assets retain their own licenses.
