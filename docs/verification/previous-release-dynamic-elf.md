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

## Published Minimal build #375

The same release's `dunit_minimal.iso` was checked on 22 December 2026
against its published asset digest:

```bash
python3 tools/check_release_dynamic_elf.py dunit_minimal.iso \
  --archive /boot/initrd.img --require-native \
  --sha256 70b3fe15d06609a3c7f05a14fb0e91867612a1015bc1b571d73a982ea091a2d0
```

The archive SHA-256 was
`06dcf63158507314fc2ceacd42fae58f9cc8b6a546080f467af30da54c81ac44`.
Of its six files, four were ELF. None used `PT_INTERP`, and the archive
contained neither the loader nor `libc.so`. The command exited 1.
Neither published #375 ISO is eligible for native dynamic retention.

## Published DWM and Minimal build #657

[Build #657](https://github.com/DunitOS/dunit-os/releases/tag/build-657-e7454f638f09bb386adedc77c7f75721d0abadbe)
was published from commit `e7454f638f09bb386adedc77c7f75721d0abadbe` on
22 December 2026. Both ISO files matched the size and SHA-256 in the
[GitHub release metadata](https://api.github.com/repos/DunitOS/dunit-os/releases/tags/build-657-e7454f638f09bb386adedc77c7f75721d0abadbe).
These images use `/boot/root-archive.bin`, not build #375's legacy path:

```bash
python3 tools/check_release_dynamic_elf.py dunit_dwm.iso \
  --archive /boot/root-archive.bin --require-native \
  --sha256 32dcffb8c2c13be25cff7e6026d8dc4a28a589d2a4e90e3fb823ad4d837a45f7
python3 tools/check_release_dynamic_elf.py dunit_minimal.iso \
  --archive /boot/root-archive.bin --require-native \
  --sha256 14141582ac5228b7cbccad330f5bfd7f6d581e85e867d4662e5644b60ff3457a
```

| ISO (GitHub asset ID) | Bytes | Archive SHA-256 | Archive files / ELF | Native / foreign `PT_INTERP` | Native loader and `libc.so` |
| --- | ---: | --- | ---: | ---: | --- |
| DWM (`924408958`) | 295,997,440 | `5266a5d0bdeaf1c8452f70dd98eab240716650859abd16347b4369354b24b3aa` | 572 / 37 | 0 / 0 | Both present |
| Minimal (`924408957`) | 75,954,176 | `206f6f3f49aa4780eb4268c87ae6b4110cf74d6c0e7198ea8da2dd88794b9857` | 6 / 4 | 0 / 0 | Both absent |

Both inventories completed and returned 1 for the absence of a native
`PT_INTERP` executable. Neither archive supplies a retained executable for
P0.1. DWM's packaged loader and `libc.so` do not qualify on their own, and
the separate development-image loader tests are not previous-release evidence.

## Published DWM and Minimal build #658

[Build #658](https://github.com/DunitOS/dunit-os/releases/tag/build-658-91496edac1f60a9779f5e65cb9e311ec0150e614)
was published from commit `91496edac1f60a9779f5e65cb9e311ec0150e614` on
23 December 2026. Each release asset was checked separately against its exact
size and the SHA-256 from the [published asset metadata](https://github.com/DunitOS/dunit-os/releases/expanded_assets/build-658-91496edac1f60a9779f5e65cb9e311ec0150e614).
Both regular ISO files matched before and after read-only host inventory of
`/boot/root-archive.bin` using the pinned release ELF checker:

```bash
python3 tools/check_release_dynamic_elf.py dunit_dwm.iso \
  --archive /boot/root-archive.bin --require-native \
  --sha256 1ee4967805514bc4094c54f3685cf8a28b3f864c7bb39f7f78923ccaf9f242c2
python3 tools/check_release_dynamic_elf.py dunit_minimal.iso \
  --archive /boot/root-archive.bin --require-native \
  --sha256 5223dc3c4b6bc93d125cbcbd40ff1965c7c66cfcbf304fb720f84c011286434f
```

| Published ISO | Bytes | Archive SHA-256 | Archive files / ELF | Native / foreign `PT_INTERP` | Native loader and `libc.so` |
| --- | ---: | --- | ---: | ---: | --- |
| [DWM](https://github.com/DunitOS/dunit-os/releases/download/build-658-91496edac1f60a9779f5e65cb9e311ec0150e614/dunit_dwm.iso) | 296,007,680 | `01ab144a2c9eac9495cf4a333d21353dab9294e857c20a6b7cdfae4ad2a733d6` | 572 / 37 | 0 / 0 | Both present |
| [Minimal](https://github.com/DunitOS/dunit-os/releases/download/build-658-91496edac1f60a9779f5e65cb9e311ec0150e614/dunit_minimal.iso) | 75,952,128 | `a0ed54280bd2017ddbf9373f95d347a4fdc227f0210af82ac39b121457070dc4` | 6 / 4 | 0 / 0 | Both absent |

Both inventories completed and returned 1 for the absence of a native
`PT_INTERP` executable. Each used a separate bounded single-CPU host run
(180-second limit; 70.067 s for DWM and 18.292 s for Minimal, including metadata,
transfer and inspection), with complete final resource samples and no surviving
inventory processes. Neither image supplies an eligible retained executable.
DWM's packaged loader and `libc.so` are still not loader consumers. This is
historical release inventory evidence only: neither ISO was booted or modified,
and it does not qualify current-image or guest ABI compatibility. P0.1's
retained dynamic executable acceptance remains open.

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
