# Experimental dual-native CLI host build

In a complete source checkout with nightly `rust-src` and `llvm-tools`:

```sh
cargo dunit build --portable-preview --portable-output target/demo-dual \
    --portable-resources resources
python3 tools/dunit_portable.py verify target/demo-dual/package
python3 tools/dunit_portable.py select target/demo-dual/package \
    --arch aarch64 --output target/arm-overlay
```

This opt-in experiment accepts one ordinary native Rust CLI project and its
existing `dunit.toml` v1. Default `cargo dunit build/run/test`, standalone SDK
layout, release packer, guest launcher and ABI remain unchanged. No general ARM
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
second-build failure cannot publish a valid new output. All outputs are new
non-overwriting directories. `select` verifies the host set and stages one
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
