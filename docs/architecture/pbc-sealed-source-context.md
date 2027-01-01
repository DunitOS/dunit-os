# Sealed source context for the isolated Live qualification

The optional source-network fixture can relocate the independently pinned
compiler, linker, archiver, fixed builder and PBC executable under
`/system/libexec/pbc-tools`, and the SDK, compiler resource headers, source
review, output review and witness under `/system/libexec/pbc-context`.
These are descendants of the existing archive-backed sealed libexec
namespace; this changes neither its kernel contract nor service grants.
The PBC executable and builder use the same fixed logical SDK inventory
and exact individual file digests through the sealed physical prefix.
There is no binary fallback from this source-only profile.

`tools/pack_pbc_source_network.py --sealed-builder ...` checks the new
builder bootstrap (50,992 bytes, SHA-256
`6ad1248c9271bf0a50b977d58970d92e2ea494035892e850cfcd0a926a279cee`)
in addition to the original independently reviewed source context.
The bootstrap comes from `tools/fixtures/pbc_source_bzip2/guest.c` with
`PBC_SEALED_TOOLCHAIN` defined. Compile with pinned host Clang 23.1.5,
target x86_64-unknown-linux-musl, strict Dunit SDK sysroot and resource
directory, `-O2 -Wall -fno-stack-protector -fno-pie -ffunction-sections
-fdata-sections -DPBC_SEALED_TOOLCHAIN`; link the object with the exact
SDK CRT, libc and compiler-rt builtins using pinned LLD, static and
non-WX, then strip. All package compilation and output verification
still run inside DunitOS with the native tools.

The ordinary native witness attempts to open the sealed compiler for
writing, create a context directory and move the SDK ancestor; all are
refused. The test fetches the source over isolated TLS, verifies all
2,252 SDK entries and produces the four previously reviewed artifacts
with their exact sizes and hashes. The independent stream roundtrip and
postfetch source-tamper refusal remain part of the gate. The attached
virtual NVMe is left byte-identical in the volatile Live mode.

This is a fixed, isolated source qualification profile, not a fully
interactive stock DWM release, general multi-user compiler confinement,
public PKI qualification, installed source package update or full OS
rolling update. The test peer's certificate never belongs in a release.
