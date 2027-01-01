# Fixed native source-first PBC Live qualification

The separate source-only recovery capsule embeds the exact reviewed upstream
bzip2 1.0.8 source files, adapted native stream witness, canonical historical
SDK inventory, actual native Clang/LLD/ar and a fixed native builder. It does
not include the previously-built package executable or libbz2 archive.

The host packer checks the source-review, current ABI inventory and SDK/tool
hashes against the independent pins and only cross-builds the fixed runner
bootstrap. Inside DunitOS `pbc -i bzip2` validates the source tree, every SDK
entry and the native tools, launches the fixed builder with no caller build
flags or recipe script, then accepts the four fresh outputs only if their
sizes and SHA-256 match the separately reviewed historical build. It copies
them to an exclusive volatile package store. Failed or incomplete candidates
are not activated or silently replaced by binaries.

The builder uses the actual native compiler, assembler/linker and archive
utility. It verifies all eight relocatable objects, the exact seven ordered
archive members, static native executable segment protections, and runs its
freshly-compiled CLI/library stream witness before staging. The output tree
and review are rechecked before ordinary native execution.

Use `tools/pack_pbc_source_live.py` with the exact source capsule/review,
restored native toolchain and fixed builder bootstrap; then
`tools/test_pbc_source_live.py --iso ...` boots with 2 GiB RAM and an ordinary
disposable regular NVMe image. Source and binary test profiles remain separate.
No external source fetcher, general build-script sandbox, public release
publisher, installed package activation or rolling OS update is implied.

## Second closed recipe: zlib

A distinct opt-in compact C fixture adds `pbc -i zlib` with the same actual
native compiler and a separately reviewed zlib 1.4 source tree. It builds 15
object files and an ordered archive, runs the upstream compression/gzip
example and verifies five declared library artifacts before the fresh
volatile stage. The initial host-reference archive mismatch is explained
by independently comparing the native archive's 15 objects; only compiler
identification metadata differs. Native output pins remain distinct from
the host reference. See [the fixture](../../tools/fixtures/pbc_source_zlib/README.md).
This legacy embedded-source fixture is not installed zlib or rolling-release
activation. A separate sealed [isolated HTTPS profile](pbc-source-network.md#second-isolated-source-recipe-zlib)
uses the same exact native output review, without embedding source bytes.
