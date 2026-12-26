# Native dual-architecture bootstrap gate

The bootstrap gate is separate from the existing x86 production releases. It
runs the same Limine ISO bytes on four native guest configurations: x86 BIOS,
x86 UEFI, AArch64 UEFI/GICv2 and AArch64 UEFI/GICv3. x86 runs the real Minimal
terminal utility test; AArch64 validates the native root archive and the current
early-kernel memory/interrupt marker contract. No ARM EL0 execution or ARM
installer is claimed.

Use a dedicated build checkout; the existing x86 image build has shared
staging under `build/`. The gates run sequentially, and the x86 source ISO
rather than staging is the source of the packaged x86 kernel and archive.
ARM kernel and four native Rust utilities have separate compiler targets and
staged output. No target binary is run on the host.

On Ubuntu 24.04 the applicable packages are gcc, nasm, lld, xorriso, mtools,
dosfstools, parted, qemu-system-x86, qemu-system-arm, ovmf and
qemu-efi-aarch64. Use the repository Rust nightly and rust-src.

```sh
make dual-arch-smoke
```

The smoke target checks the Limine v8.7.0 binary tag, exact commit and hashes
of the EFI/BIOS assets and host tool inputs. It refuses to modify the revision
of an existing different Limine checkout; use an isolated checkout with the
tested inputs. The host installer tool is rebuilt from the checked input
files. This pin applies to the bootstrap gate, not to the existing release
pipeline.

The output directory must be new and below `build/`. Use
`make dual-arch-smoke DUAL_ARCH_SMOKE_OUT=build/another-dual-smoke` to repeat
without overwriting an earlier result. To qualify existing artifacts without
rebuilding:

```sh
python3 tools/dual_arch_smoke.py --reuse-build \
    --x86-iso build/dunit_minimal.iso \
    --arm-kernel build/green-tea-aarch64.elf \
    --arm-userspace build/architectures/aarch64/userspace \
    --out-dir build/reused-dual-smoke
```

The result contains staged `x86-64/`, `aarch64/`, `dual-bootstrap.iso` and
`evidence/`. The evidence records the exact same ISO digest before/after
each run, firmware and bootloader identities, source/toolchain identity,
marker suite hashes, executable payload hashes and the harness's JSON/serial
reports. Existing x86 and ARM marker suites remain authoritative; a missing
marker, boot failure, altered ISO or incomplete proof fails the gate.

The cross-architecture GitHub Actions workflow runs independently with
read-only repository permissions and uploads evidence only. It never
publishes the early ARM bootstrap as a release. Unpinned distro and Rust
nightly versions are recorded; byte-identical reproducible release builds
remain a separate goal.

Primary dependency references:
- [Limine v8 configuration](https://github.com/Limine-Bootloader/Limine/blob/v8.x/CONFIG.md)
- [Limine v8 boot media](https://github.com/Limine-Bootloader/Limine/blob/v8.x/USAGE.md)
- [Ubuntu AAVMF firmware package](https://packages.ubuntu.com/noble-updates/all/qemu-efi-aarch64/filelist)
- [Ubuntu QEMU system Arm binaries](https://packages.ubuntu.com/noble/amd64/qemu-system-arm/filelist)
