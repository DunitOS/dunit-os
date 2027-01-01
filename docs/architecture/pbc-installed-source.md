# Opt-in installed compact C source fixture

The regular-image test profile in `tools/test_pbc_installed_source.py` uses
existing DunitFS V3 for read-only System and protected Data on a private 384 MiB
UEFI/NVMe image, with the existing 160 MiB expanded System geometry. It does
not change the production native installer, its 32 MiB System, partition
formats, mount layout or capability assignments. The host formatter seeds
only the immutable System and initially empty Data anchors. No package
candidate or generation record is seeded by the host.

The full historical 2252-entry native SDK is independently checked before
selecting the 560 exact compact C entries: C headers, Clang resource headers
and five C link inputs. The compact inventory has its own pin; the source and
output review identities are distinct from the full Live SDK. The historical
four output file hashes remain the comparison oracle, which the actual
compact native build reproduced. This fixture includes native Clang, LLD,
LLVM ar and a separately pinned ordinary recipe driver. It does not contain
C++ headers/libraries, a ready bzip2 executable, or downloaded source code.
The current complete test profile fits 636 System nodes and about 27 MiB spare
in the existing V3 geometry, without filesystem or ABI changes.

`pbc -i bzip2` first verifies the immutable source context (including the
exact SDK and tools), then requests the existing one-shot HTTPS fetcher via
the authenticated private shell broker. The source-only profile rejects
`--binary` before consuming that request. The ordinary PBC worker repeats
context verification, extracts the pinned source into a fresh volatile
`/tmp/bzip2-src`, performs the native C build and independently verifies all
four resulting files. The protected journal is initialized and candidate
staged/selected only after that succeeds; the managed worker rechecks exact
bytes using the existing scoped root and input grants. `pbc run bzip2 -h`
uses this fixture's explicit first head, independently verifying the selected
graph. Old binary and full Live profiles retain their established pins.

The init broker retains uncertain direct ordinary children and possibly
granted writers rather than starting another protected operation. The
ordinary recipe driver does not inherit network or managed write handles.
Volatile source/build directories are not an adversarial local build sandbox;
retirement of every compiler descendant or hostile parallel ordinary writer
is not qualified. The independent final exact output verification remains
mandatory before protected staging.

The test exercises actual HTTPS source fetch, native compilation, package
selection, cold offline execution, corrupt response, absent link, duplicate
fetch refusal and a changed SDK header before fetch. It independently checks
protected file/tree absence on failures, matching journal/file hashes on
success, unchanged ESP/System/GPT, and clean fsck. See the fixed builder
recipe in `tools/fixtures/pbc_source_bzip2/build-installed-builder.sh`.
The isolated test CA is generated per fixture and never distributed in a
production release. This is not a public GitHub trust policy, production
installer qualification, general package catalog, or OS rolling update.
