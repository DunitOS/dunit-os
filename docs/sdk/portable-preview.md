# Dual-native CLI host build profile

In a complete source checkout with nightly `rust-src` and `llvm-tools`, new
native Rust CLI projects use the portable build profile automatically:

```sh
cargo dunit new demo
cd demo
cargo dunit build
```

This generator writes `[package.metadata.dunit]` with
`build_profile = "portable-static-cli-v1"` to **Cargo.toml only**, not the
installed `dunit.toml`. An ordinary build compiles both native targets and
prints the immutable generation's package and separate symbols directories
under `target/dunit/portable-profile/<app-id>/<artifact-index-sha256>/`.
Repeated identical builds verify and reuse that exact generation; a changed
artifact set produces a new generation. A failed architecture publishes no
new generation. A conflicting/tampered generation fails rather than being
silently overwritten. Specify a fresh `--portable-output` when an exclusive
named output is wanted. Assets remain explicitly scoped: add
`--portable-resources /path/to/regular-assets` to include common resources;
no project-directory auto-discovery. No per-ISA build flags are needed.

Older projects without the Cargo metadata, new standalone SDK projects and
new GUI/TUI projects retain their existing x86_64 build. `new --build-profile
x86_64` generates the legacy CLI; `build --build-profile x86_64` intentionally
requests a single ISA for one invocation. `build --build-profile portable`
opts an existing full-source native CLI into the automatic build. GUI/TUI,
standalone and malformed profile requests fail explicitly, never downgrade an
automatic portable build to x86. C/C++ toolchains remain unchanged. The native
`run` and `test` commands remain **x86-only**; they explain that limitation for
profiled projects rather than implying ARM general execution support.

The original explicitly named preview command remains available unchanged:

```sh
cargo dunit build --portable-preview --portable-output target/demo-dual \
    --portable-resources resources
python3 tools/dunit_portable.py verify target/demo-dual/package
python3 tools/dunit_portable.py select target/demo-dual/package \
    --arch aarch64 --output target/arm-overlay
```

The experimental host artifact contract accepts one ordinary native Rust CLI
project and its existing `dunit.toml` v1. Legacy projects, standalone SDK layout,
release packer, guest launcher and ABI remain unchanged. No general ARM
application/session support is claimed. The host preview builds both static
native target profiles, uses the same Cargo.lock, isolated architecture target
paths, exact reported executable identities and native ELF checks. Its ARM
output additionally passes the production static loader plan host fixture.
Target-capable LLVM stripping is checked against unchanged load identity and
both exact ELFs; the original symbol-bearing ELFs stay outside deployment in
`symbols/<arch>/` (not a promise of source-line debug metadata). Each stripped
ELF is compressed separately with deterministic gzip.

One host-only package directory contains one normalized existing v1 manifest,
a generated strict artifact index, both architecture payloads, and explicitly
selected regular common resource bytes. The preview deduplicates common bytes
by SHA-256 inside this directory, while logical resource paths remain distinct
under `assets/apps/<app-id>/`. Resource paths, sizes, digests and aliases are
bounded. It does not award access to those paths or replace the existing asset
policy. A complete valid set is required even to select a single architecture;
wrong-machine bytes, missing variants, malformed index, traversal, tamper or
second-build failure cannot publish a valid new output. Explicit preview/select outputs are new non-overwriting directories; default profiled build generations are immutable
and reuse exact identical content. `select` verifies the host set and stages one
native executable plus existing logical manifest and resources into a plain
private archive overlay; it does not install or run the app, and does not
introduce a guest package or disk format. Host index hashes are integrity, not
publisher authenticity. Local host staging currently needs both payloads for
verification; selected network delivery is a future distribution concern.

Real native verification must use the official QEMU harness and existing
qualified execution contracts. Early ARM private admissions can prove bounded
selected CLI behavior with explicit grants, not a production launcher. Native
ARM general CLI/TUI/GUI and public multi-architecture installer are separate
acceptance gates; see the portable application design proposal.

## Future native selection boundary (not implemented)

The actual kernel ELF decoder already rejects a header machine which differs
from its explicit `decoder::Architecture` (x86-64 62, AArch64 183). Kernel entry and
HAL ownership use compilation `target_arch`; the two native payloads are not
interchangeable. The host preview selects an explicit architecture for private
archive preparation. Do not select an installation target via the build host's
`uname`/Python machine value: the selected boot target may be a different ISA.
A future qualified native launcher/installer should use its own actual compiled
native architecture or a validated explicit target image architecture, select
only that variant, verify digest/ELF load plan and ABI before use, and reject
missing/corrupt/wrong-ISA variants without running the other target. Keep the
current installed logical app identity and capability admission unchanged.
The current ARM private static app fixture is not that launcher, and the
public installer/catalog and runtime APIs are deliberately untouched.
