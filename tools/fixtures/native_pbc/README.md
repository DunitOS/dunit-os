# Native PBC stage verification

The Full developer image contains `/app/pbc`. The command is read-only:

```
/app/pbc --verify-stage ROOT MANIFEST TRUSTED_MANIFEST_SHA256
```

Prepare a local stage and manifest with the Dunit-PB host reviewer. The
operator must obtain the manifest SHA-256 from the independent reviewed
output, not from an untrusted stage. The manifest pin binds its plan, SDK and
ABI identities; the host checks these against independently chosen inputs.
The native verifier checks the same pinned bytes, own architecture target,
strict manifest schema, ownership conflicts, file types, complete directory
listings and actual file sizes and SHA-256 digests through existing read-only
FileCap handles. The stage must be quiescent; this is not an immutable snapshot
or an activation check. Native FileStat does not expose executable mode, and
this command does not prove running ABI identity, publisher authentication,
dependency compatibility or an atomic install. There are no filesystem writes,
new rights, scripts or executable launches.

The supported manifest subset is bounded ASCII JSON, at most 128 KiB, 128
packages, 512 files, 512 MiB payload, 64-byte path components and 16 components.
Unsupported documents are refused rather than silently accepted.

`python3 tools/fixtures/native_pbc/make_fixture.py NEW_SCRATCH_DIR` generates
original inert data and test markers. Its synthetic context hashes are not
qualification of real recipe packages. On a normal Full developer image use
`tools/qemu_test.py --build --initrd-overlay <dir>/overlay --markers-file
<dir>/markers.json --workdir <dir>/run --cmd-timeout 60 --boot-timeout 120
--timeout 420 --post-boot-delay 3 --settle 4`.

2027-01-01: an x86_64 native ET_EXEC (98,240 bytes) was built offline and
run in an isolated Minimal developer overlay with the release kernel under
BIOS QEMU TCG (q35, two CPUs, 512 MiB). All eight commands passed their
expected exit status and returned clean VFS handles: valid 3 files/4,782
bytes; refused tampered content, extra and missing files, bad pin, traversal,
wrong architecture and duplicate owner. No required markers were missing or
forbidden markers observed. No installation or physical test is claimed.

## Copy a verified candidate into a new directory

```
/app/pbc --stage ROOT MANIFEST TRUSTED_MANIFEST_SHA256 /persist/pbc-stage-NAME
/app/pbc --verify-stage /persist/pbc-stage-NAME/packages /persist/pbc-stage-NAME/review.json TRUSTED_MANIFEST_SHA256
```

This copies only into an exclusively created new direct child of `/persist`.
The name suffix is lowercase ASCII, digits, hyphens or underscores; the
whole leaf must fit 48 bytes and package-relative destination paths 120
bytes. The source and manifest must be quiescent; the destination parent
must not have concurrent writers. PBC validates the source and rejects
invalid paths before creating anything; while copying it streams and
checks each hash, explicitly syncs created handles and rereads all bytes.
The exact manifest is copied as `review.json` and package directories
under `packages`. No existing candidate is overwritten, no activation
record is created, and no new system permission is granted.

If interrupted, an incomplete fresh root may remain. Do not retry with the
same name or admit it into an active configuration. No automatic deletion
or rename is performed. Keep the externally obtained original manifest pin.
A live MemFS `/persist` is volatile and its Sync is a no-op; actual persistent
DunitFS requires a separate reboot/recovery test. This is not a protected or
immutable package generation and it does not install runnable applications.

Generate the separate staging controls with
`python3 tools/fixtures/native_pbc/make_stage_fixture.py NEW_SCRATCH_DIR`,
then use the generated `markers-stage.json` with the same QEMU harness and
its generated `overlay` on a disposable volatile Minimal/Full developer run.

2027-01-01: x86_64 offline release ELF and all 11 isolated Minimal BIOS QEMU
TCG live `/persist` controls passed. Invalid source overlap, tampered bytes,
wrong pin and invalid destination each left no candidate; a valid copy
succeeded, a different valid candidate with the same destination refused
`EEXIST`, and independent verification of the original copied tree returned
3 files/4,782 bytes. Both successful and nine refused executions released
all VFS handles. No required markers missing, no forbidden hits.
