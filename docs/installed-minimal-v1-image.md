# Experimental installed Minimal session image

The installed-session image is a separate host-installer option. It does not
change the Live ISO, the regular disk installer, or the previous experimental
`--disk-root` layout. Use a new regular image path; the installer does not
rewrite, migrate, or mount an existing installation or any physical device.

```bash
python3 tools/install_disk.py build/minimal-session-v1.img --profile minimal \
  --disk-root --installed-system-v1 --yes-i-know-this-erases-the-disk
```

System and Data default to DunitFS v2. Add `--data-fs-version 3` for the larger
Data node table or `--system-fs-version 3` for a 1,024-record read-only System
table. The System option is only accepted for a fresh regular installed-session
image. It uses the same Minimal app and asset manifest and does not migrate a
v2 image or install a full desktop. To skip the installer build, first run
`make all userspace IMAGE_PROFILE=minimal INSTALLED_SYSTEM_V1=1` and add
`--no-build` to the installer command. Building the extra static init artifact
does not add it to the Minimal Live archive.

The [installed image manifest](../images/minimal/installed-system-v1.json)
selects separately verified static executables and policy files for the
read-only System partition. Its root has `/system/bin` for init and base tools,
`/system/services` for service policy, `/system/share` for the layout marker,
and separate `/apps/<id>/bin` trees. Data starts with just the `users` and `var`
directory anchors. Before staging, the formatter checks the System tree
against the chosen table's record and block limits. The kernel requires both
valid System headers to describe one publication, with the exact live bitmap
and a canonical tree. On either version, it exposes System read-only without
mirroring or repairing damaged metadata. Writable Data validation is separate.

The installed menu entry requests `dunit.root=session-v1`; **Archive Recovery**
requests `dunit.root=recovery`. Its independent ESP archive contains only a
static rescue shell and the recovery search path, not the installed init,
service manifest, or installed applications. The finished image is flushed
before publication, and a concurrently created destination is not overwritten.

Run `python3 tools/test_installed_system_image.py` for scratch-only host checks
of the image layout, rescue contents, and publication failures. These checks do
not boot a guest or qualify any hardware.

The existing guest runner can exercise an individual software lane with
`python3 tools/test_installed_session.py --system-fs-version 3 --data-fs-version 3 --lane bios-ahci --accel tcg`.
The private v3 fixture seeds more than 64 System records and reads an exact
asset before and after two QMP resets. A separate copy with a damaged mirror
must enter recovery and leave both partitions unchanged.

The read-only System v3 candidate based on `99da7b7`, with Data also explicitly
set to v3, passed all ten scenarios
per lane on BIOS/AHCI, UEFI/AHCI, and UEFI/VirtIO in QEMU TCG. BIOS/VirtIO is
**unqualified**: both that candidate and the exact unpatched `99da7b7`
Minimal control timed out at 180 seconds before a serial byte. The cause was
not established. That result is neither a v3-specific regression finding nor
a four-lane pass.

After merging the Data bitmap changes, the candidate based on `a988109`
passed all ten BIOS/AHCI scenarios again in QEMU TCG with **System v3 and
Data v3**. The private lane verified exact System asset and Data readbacks
through two real QMP resets, read-only System and unchanged protected
partitions, torn-mirror recovery, explicit Archive Recovery, and legacy boot.
This repeat qualifies that merged BIOS/AHCI test only, not a rerun of the
other original lanes. These checks do not qualify a full installed desktop,
a migration, or physical hardware. The separate
[read-only DWM preflight](verification/installed-dwm-preflight.md) measures
why the full stock desktop payload does not fit the current System geometry.
