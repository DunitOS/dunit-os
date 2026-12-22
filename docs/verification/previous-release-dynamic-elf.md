# Retained dynamic ELF preflight

Before a P0.1 compatibility run, identify an executable from a published DWM
asset that actually requests the native musl interpreter. A packaged loader
or `libc.so` is not a consumer of that loader and does not qualify as a retained
executable. Development-only programs rebuilt from an old source revision are
not published payloads either.

Run the host inventory against the downloaded ISO with its recorded SHA-256:

```bash
python3 tools/check_release_dynamic_elf.py dunit_dwm.iso \
  --sha256 <published-iso-sha256> --require-native
```

This checks the ISO bytes before extracting the DUNITRD1 archive with `xorriso`.
It prints JSON with both hashes, archive and ELF counts, runtime-file presence,
and the path, ELF type, interpreter, size and digest of each supported x86_64
ELF with `PT_INTERP`. Native and foreign interpreter paths are separated;
unsupported ELF architectures and byte orders are listed but not classified.
`--require-native` exits 1 if there are no native candidates, after printing
the inventory. A hash or ISO extraction error, invalid initrd, or malformed
ELF headers encountered within the supported x86_64 profile exit 2. Run
`python3 tools/test_release_dynamic_elf_host.py` for the host checks (`xorriso`
is required for the synthetic ISO cases).

## Published DWM build #375

The [published build #375](https://github.com/DunitOS/dunit-os/releases/tag/build-375-96402e16274a305132675ddd9b50768f41cb4c06)
uses the legacy `/boot/initrd.img` path. Its `dunit_dwm.iso` was checked on
21 December 2026 against the digest in the
[GitHub release asset metadata](https://api.github.com/repos/DunitOS/dunit-os/releases/tags/build-375-96402e16274a305132675ddd9b50768f41cb4c06):

```bash
python3 tools/check_release_dynamic_elf.py dunit_dwm.iso \
  --archive /boot/initrd.img --require-native \
  --sha256 954033974546a3480bc56b9e8e4943831d90b24c7af0cc1e6ccc093940cc72d8
```

The archive SHA-256 was
`d7d68cd493f5a59c731c1b4e8ddc646b3f34f925f1add3be6f00abc1d0a266e8`.
It contained 494 files, including 26 ELF files. None of those ELF files had
`PT_INTERP`; the archive also contained neither the native loader nor `libc.so`.
The command therefore exited 1. Build #375 is a static retention baseline only.

## Runtime acceptance remains open

Once a release has a native candidate, take bytes from its pinned asset and
retain the original path and hash. Boot the current OS, not the old release,
through `tools/qemu_test.py` with the exact executable as an archive overlay.
Confirm the overlay's packed bytes match, use the current loader and any needed
runtime files, and check a known observable result, exit status, resource
cleanup and absence of unexpected faults. If the specimen needs separately
retained shared libraries, record and verify their identity too. Keep the
serial log and image and executable identities with the result. The host
inventory does not certify dependency resolution, ABI compatibility, guest
execution or physical boot.
