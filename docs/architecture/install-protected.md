# Protected installed-session installer (UEFI)

The stock Minimal and DWM Live installers retain their existing legacy
two-partition behavior. A separately built protected Minimal Live ISO installs
the actual opt-in installed session used by PBC. It is not a DWM release
profile and does not imply network package installation or OS activation.

Build the current native x86-64 kernel and stock Minimal userspace, with the
installed init and PBC programs included in the build output but not in stock
Live:

```sh
make iso-minimal INSTALLED_SYSTEM_V1=1 INSTALLED_PBC_V1=1
python3 tools/pack_protected_installer.py --live-archive build/initrd.img \
  --out-dir build/protected-installer --iso
python3 tools/test_protected_installer_package.py --bundle build/protected-installer \
  --live-archive build/initrd.img
python3 tools/test_protected_installer.py --bundle build/protected-installer \
  --iso build/protected-installer/protected-live.iso --accel tcg
```

The packer accepts a fresh ordinary directory only and reuses the established
formatters. It verifies the identical current stock Live inventory and emits a
144 MiB independent installed-rescue ESP, 32 MiB read-only System V2 image and
a geometry-independent 256 KiB directory-only V3 node seed. The last two and a
512-byte manifest are separate immutable assets in the Live archive. The
manifest contains exact lengths and SHA-256 digests of all three sections.
Those digests bind the payload to the trusted boot media; they are not publisher
signatures or a substitute for verified distribution.

In the dedicated Live terminal, preview one of the three plans:

- `install.dunit nvme0n1 --plan-whole`: destructive whole disk, followed by
  `install.dunit nvme0n1 --apply-whole --yes`.
- `install.dunit nvme0n1 --plan-free 10240`: exact 10 GiB previously unallocated
  region, followed by `install.dunit nvme0n1 --apply-plan --yes`.
- `install.dunit nvme0n1 --plan-partition 7`: replaces only the explicitly
  selected partition; same preserving confirmation.

The protected ISO refuses the unpreviewed legacy install command. Missing or
invalid protected payload assets fail closed, including the dedicated
144 MiB UEFI-only payload without its required assets. All modes
require a writable device with 512-byte logical sectors and a known write
ordering contract. The protected installer is UEFI-only. It never shrinks
existing partitions or writes a previous EFI partition in preservation mode.
It consumes the exact pending plan once, verifies the GPT snapshot before and
after payload writes, verifies every ESP and System byte and both Data
superblocks/slots, and checks the actual mounted-session prerequisites without
publishing a mount or creating a process. Only then is GPT committed and read
back. Recovery on GPT commit failure restores and rechecks original metadata;
the explicitly selected user extent may already be overwritten.

The fixed System/ESP sizes leave 10064 MiB of Data in the exact 10 GiB region.
V3's bounded resource ceiling is raised from 8 to 16 GiB without changing its
wire format. Old kernels reject volumes beyond their original ceiling; there
is no migration claim. Larger whole-disk extents are explicitly rejected
rather than silently truncated. 4Kn installation, storage controllers not yet
supported by the block layer, physical hardware tests, signed network
generation activation and rolling OS upgrades remain separate qualifications.

On reboot, the independently packed ESP selects `dunit.root=session-v1`, the
real installed init supplies the scoped managed-root capability, and ordinary
ambient writes into the protected store remain denied. Data is never mounted or
granted during the installer session.

The acceptance tool creates only new disposable ordinary files, exercises
confirmation/cancel, checks both GPT copies and exact non-target bytes, checks
the initial Data seed and live/installed payload identity, then cold-boots the
disk twice and verifies PBC initialization, protected-write denial, ordinary
persistent files and clean fsck. It makes no claim about physical machines.
