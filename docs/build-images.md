# Dunit release images

Every new release contains two ISO files:

| Image | Boot mode | Included software |
| --- | --- | --- |
| `dunit_dwm.iso` | DWM desktop | GUI apps, Settings, desktop profiles, Lua, native C toolchain, music playback and base utilities |
| `dunit_minimal.iso` | Terminal | `dsh`, `dufetch`, `calc`, `fsck_dunit` and the command search path |

Both images use the same kernel, native ABI and DUNITRD1 archive format. Minimal
omits GUI executables, desktop services, themes, icons, fonts, wallpapers, Lua
and compiler payloads. It does not remove kernel mechanisms or change the ABI.
The DWM image includes the shared musl runtime at `/system/lib/libc.so` and
`/system/lib/ld-musl-x86_64.so.1` for dynamic native C applications. Minimal
ships the static base utilities without those runtime files.
[Music playback](architecture/audio.md)

At the Minimal ISO's kernel-terminal prompt, use an explicit path, for example
`exec /app/dufetch`. Command-name lookup belongs to the userspace shell (`dsh`).

Both retain the live installer and BIOS/UEFI boot support. Minimal uses a 64 MiB
FAT32 installer payload instead of DWM's 128 MiB payload. The in-OS installer
already derives the ESP partition size from the payload length. This preserves
the existing filesystem format and installation path. The installer volume and
kernel account for most of the Minimal ISO size, not its small userspace archive.

The live ISO stores the DUNITRD1 archive at `/boot/root-archive.bin`. The
alternate filename avoids a boot failure reproduced with Ventoy's default
ISO mode. Installed ESPs keep `/boot/initrd.img`.

## Build

Use the normal Linux build dependencies described in the README. The image
verification tools additionally require Python 3.11 or later (`tomllib`),
`xorriso` and `mtools`. UEFI tests use OVMF.

```bash
./build_iso.sh       # both release images
make iso-release    # both, after dependencies/submodules are available
make iso-dwm        # build/dunit_dwm.iso
make iso-minimal    # build/dunit_minimal.iso
```

Release builds run sequentially because kernel outputs and staging directories
are shared. Each ISO gets a fresh staging directory. Existing files in
`build/userspace` cannot leak into a release archive: the packer requires the
applications listed in the selected profile and rejects missing ones.

Composition is declared in [Minimal](../images/minimal/profile.json) and
[DWM](../images/dwm/profile.json) manifests. They select Rust and C applications,
assets, services, toolchain inclusion, boot configuration and installer volume
size. Each archive records its profile in `/system/share/dunit-image.json`.
DWM includes the compositor's current shared-buffer helper and all applications
registered in the default desktop configuration.

The packer strips debugging symbols from declared applications and system tools
while retaining their original host binaries. Assets, SDK objects and explicit
`--initrd-overlay` files keep their exact bytes, including ELF files used as data
or failure fixtures.

The internal `full` profile preserves the existing developer test payload and
smoke fixtures. `make iso LIMINE_CONFIG=limine_test_terminal.conf` still writes
`build/microkernel.iso` for those tests. This internal image is not a third
release edition and is not uploaded as a release asset.

For disk images, the installer accepts the same profile:

```bash
python3 tools/install_disk.py build/minimal-disk.img --profile minimal \
  --yes-i-know-this-erases-the-disk
```

The example target is a regular image file. Real disk installation remains an
explicit destructive operation.

## Experimental Minimal disk root

This is a separate, opt-in **regular-file image**. It does not change standard
Minimal, DWM, the Live kernel installer, or the default installed boot.

```bash
make iso-minimal
python3 tools/install_disk.py build/minimal-root.img --profile minimal --disk-root \
  --no-build --yes-i-know-this-erases-the-disk
```

The boot menu defaults to **Dunit Minimal - Installed**. The kernel checks the
Limine-reported GPT disk and ESP identity, then requires unique System and Data
partitions on that same disk. The host image seeds ordinary applications and
assets in DunitFS v2 without changing the on-disk format. System mounts
read-only at `/`, Data is writable at `/persist`, `/tmp` is temporary RAM,
and the kernel device filesystem remains at `/dev`. GPT identity and DunitFS
consistency checks do not authenticate code. Ordinary installed terminal
applications and descendants run without system-control. Neither the installed
nor recovery terminal starts a privileged supervisor, so VFS interpreter lookups
do not run with system-control. The kernel terminal keeps the physical display
and input seat; applications still use foreground standard input and output,
and ordinary device files such as `/dev/audio` are unchanged. In the installed
terminal `fsck_dunit` inspects Data; in archive recovery it has no implicit
on-disk target. An inconsistent Data allocation bitmap prevents writable mount.

Choose **Dunit Minimal - Archive Recovery** to boot the ESP archive instead.
An unavailable, ambiguous, or unusable installed layout also falls back to the
archive. In either case `/persist` is temporary RAM, not an automatically
discovered disk; rebooting discards those recovery writes. Use the Live or
default terminal for raw disk reads or explicit disk administration. This does not migrate
existing installations or qualify installed desktop/service boot.

Empty Data uses DunitFS v2 (64 node records) by default. To provision a new
regular image with a DunitFS v3 Data partition (1,024 records, including
directories), opt in explicitly:

```bash
python3 tools/install_disk.py build/minimal-root-v3.img --profile minimal \
  --disk-root --data-fs-version 3 --no-build --yes-i-know-this-erases-the-disk
```

System stays v2. V3 is bounded to 8 GiB per Data partition and requires a
kernel with DunitFS v3 support. The installer does not convert an existing
volume: it stages a complete new image and replaces the named output only
after finishing and flushing it. Use a new output path to keep an existing
image. This option does not accept a block device or change the Live installer.

Run the opt-in acceptance suite after building Minimal:

```bash
python3 tools/test_disk_root_format.py
python3 tools/test_installed_disk_root.py --accel kvm  # or --accel tcg
```

The suite uses disposable disk images and checks BIOS/UEFI × AHCI/VirtIO
boot, distinct disk/archive executable bytes, denied admin rights in parent
and child processes, System immutability, Data persistence, empty or damaged
volumes (including CRC-valid allocation mismatches), metadata resource pressure,
and manual/automatic archive recovery.

Qualify opt-in v3 Data separately:

```bash
python3 tools/test_dunitfs_scale.py --accel kvm --matrix
```

Each firmware/bus lane uses a new disposable image, syncs 1,000 files,
checks both directory interfaces and node exhaustion, then checks the
contents and configuration after two resets. A clean result tests
persistence across guest resets, not sudden power loss on physical media.
Use `--accel tcg` without `--matrix` for one software-emulated BIOS/AHCI lane.

Opt-in v3 Data mounts writable only if its block transport supports ordered
write completion or an explicit barrier. If the driver cannot declare support,
boot uses the archive recovery path (`data-ordering`) instead of writing to
that Data partition. This does not change the default v2 image or its mount
policy. The transport acknowledgment is not a guarantee against physical
media failure.

V3 publishes the inactive metadata slot before the first header, then mirrors
the confirmed header. If publication fails, later mutations cannot replace its
staged bytes. An authorized `fsync` can resume the same generation. A fresh
mount and `fsck` do not write: a valid split can be completed during an
authorized sync or before another authorized mutation. If no suitable handle
is available after a live error, use a controlled restart or recovery rather
than retrying unrelated writes. An invalid publication is not repaired
automatically. This orders metadata; it does not roll back in-place file writes.

The recovery fixture uses a one-shot emulated write error on private regular
images and reopens the same image without the fault. It checks the complete
old or new directory manifest, the expected `fsck` verdict, and absence of
writes in read-only phases:

```bash
python3 tools/test_dunitfs_recovery.py --accel kvm
```

This is not a physical power-cut test.

## Verify

Build and boot either release through the standard harness:

```bash
python3 tools/qemu_test.py --build --variant minimal \
  --markers-file tools/minimal_markers.json --timeout 240

python3 tools/qemu_test.py --build --variant dwm \
  --markers-file tools/dwm_release_markers.json \
  --ready-marker 'gui_server: desktop ready' --linger 3 --timeout 300
```

`--variant` selects its own profile and boot configuration. Existing `--build
--config ...` tests keep their full developer payload. To test a previously
built release, use `--iso build/dunit_minimal.iso` or `--iso build/dunit_dwm.iso`.
Add `--uefi` to check its firmware path.

Check actual ISO contents, including the embedded installer's initrd:

```bash
python3 tools/test_image_profiles.py
python3 tools/check_image_profile.py build/dunit_minimal.iso minimal
python3 tools/check_image_profile.py build/dunit_dwm.iso dwm
```

The checker validates exact application and service sets, boot configuration,
profile metadata, desktop registry executables and required runtime tools.
For DWM it checks that the packaged musl loader and `libc.so` are byte-identical,
have a valid native ELF entry point, and declare no interpreter or shared-library
dependencies. The checker extracts the installer's FAT image and
compares its initrd byte for byte with the live initrd. Minimal rejects every
extra payload file.

Release acceptance requires host composition checks, both BIOS/UEFI boots and
production desktop interactions. Build sizes vary with payload and revision;
measure the actual artifacts rather than relying on an old size estimate.
Historical validation is separate from a fresh run of the commands above.

## Release publication

The GitHub workflow builds both editions and checks their contents, BIOS/UEFI
boot behavior and the existing compiler-warning and boot-marker budgets before
creating a release draft. It also runs the native musl loader tests in the
developer smoke image. It uploads only `dunit_dwm.iso` and
`dunit_minimal.iso`, verifies that both named assets are present, then publishes
the draft. A failed build or test prevents publication; a failed/incomplete
upload leaves the release unpublished. Tags point to the exact tested commit.

## Offline release image receipt (local integrity)

`tools/release_receipt.py` is an optional local observation tool for the two
release ISO names `dunit_dwm.iso` and `dunit_minimal.iso`. A builder supplies
JSON containing the already captured `rustc`, `cargo`, `linker`, `xorriso`
versions and exact `limine_commit`; the tool does not download tools or
change the release workflow. The tracked checkout must be clean.

```sh
python3 tools/release_receipt.py create --repo . --artifact-dir build \
  --tool-versions build/tool-versions.json --output build/release-receipt.json
python3 tools/release_receipt.py verify --artifact-dir build \
  --receipt build/release-receipt.json
```

The receipt records exact source and gitlink identities, byte sizes and
SHA-256 hashes. It is not a build attestation, cryptographic signature or
proof of publisher authenticity; continue independent image/profile checks
and release verification. Verification needs only the supplied receipt and
two fixed-name artifacts. It never trusts artifact paths supplied by the
receipt. No signed update or Secure Boot support is implied.
