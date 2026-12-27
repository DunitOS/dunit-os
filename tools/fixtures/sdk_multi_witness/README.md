# Public SDK multi-window witness

This is a non-installed native fixture for
`dunit::window::multi::MultiWindowConnection`, rather than the low-level wire
witness in the adjacent `multi_surface_witness` directory. It requires the
native multi-surface and screen-info capabilities. The ordinary interaction
test observes one process with two independent top-level surfaces: real
pointer and key input, resize of one without resizing the sibling, close
one, continued repaint and input in the other, followed by final Exit 0.

Build with the same pinned userspace Rust toolchain as the system:

```sh
cargo build --manifest-path tools/fixtures/sdk_multi_witness/Cargo.toml \
  --release --target "$PWD/userspace/x86_64-unknown-none.json" \
  -Zbuild-std=core,alloc -Zbuild-std-features=compiler-builtins-mem \
  -Zjson-target-spec --locked
```

Stage the ELF and manifest in a disposable Dunit image; set the witness as
the only startup app and use `tests/live.py` with that ISO, OS checkout and
QEMU firmware path. The file names and labels in the test are the same as
the wire fixture; the application source is different and calls the public
SDK methods directly. This proves the ordinary tested x86-64 SDK path,
not Qt QPA, popup, hardware or ARM support.
