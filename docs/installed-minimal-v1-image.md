# Experimental installed Minimal session image

The installed-session image is a separate host-installer option. It does not
change the Live ISO, the regular disk installer, or the previous experimental
`--disk-root` layout. Use a new regular image path; the installer does not
rewrite, migrate, or mount an existing installation or any physical device.

```bash
python3 tools/install_disk.py build/minimal-session-v1.img --profile minimal \
  --disk-root --installed-system-v1 --yes-i-know-this-erases-the-disk
```

Add `--data-fs-version 3` for the larger Data node table; System always uses
DunitFS v2. To skip the installer build, first run
`make all userspace IMAGE_PROFILE=minimal INSTALLED_SYSTEM_V1=1` and add
`--no-build` to the installer command. Building the extra static init artifact
does not add it to the Minimal Live archive.

The [installed image manifest](../images/minimal/installed-system-v1.json)
selects separately verified static executables and policy files for the
read-only System partition. Its root has `/system/bin` for init and base tools,
`/system/services` for service policy, `/system/share` for the layout marker,
and separate `/apps/<id>/bin` trees. Data starts with just the `users` and `var`
directory anchors. The formatter checks the new System tree against v2's
64-record limit and the partition's block capacity before staging.

The installed menu entry requests `dunit.root=session-v1`; **Archive Recovery**
requests `dunit.root=recovery`. Its independent ESP archive contains only a
static rescue shell and the recovery search path, not the installed init,
service manifest, or installed applications. The finished image is flushed
before publication, and a concurrently created destination is not overwritten.

Run `python3 tools/test_installed_system_image.py` for scratch-only host checks
of the image layout, rescue contents, and publication failures. These checks do
not boot a guest or qualify any hardware.
