# Native top-level surface witness

This is a non-installed test application. It negotiates mandatory DGUI
multi-surface v1 (bit 5) only. It creates two differently coloured top-level
surfaces in one native process and uses the real authenticated protocol
connection, buffer mapping and release lifecycle. The QMP test drives
ordinary mouse/keyboard input, a resize, a cross-window right-button grab and red close controls.

Build with the same pinned Dunit userspace Rust toolchain as the system:

```sh
cargo build --manifest-path tools/fixtures/multi_surface_witness/Cargo.toml \
  --release --target "$PWD/userspace/x86_64-unknown-none.json" \
  -Zbuild-std=core,alloc -Zbuild-std-features=compiler-builtins-mem \
  -Zjson-target-spec --locked
```

Stage the application ELF and `dunit.toml` in a disposable Dunit image with
a compositor build supporting the feature; configure this witness as the
only startup application. The test runner accepts that image, the actual
OS checkout and the QEMU firmware directory.

```sh
python3 tools/fixtures/multi_surface_witness/tests/live.py \
  /path/to/disposable.iso /path/to/new/output --os "$PWD" --firmware /path/to/qemu-data
```

The runner checks actual frame colours, authoritative window geometry,
per-surface pointer/key routing and preserved input state across resize.
The first close request must be refused without hiding that surface, which
then receives new keyboard input and repaints. The second close request
closes the first surface without exiting the process; the second must
receive fresh input, repaint, then close and exit normally. Screenshots,
serial and receipt are real QEMU outputs. A failed gate does not imply
multi-surface support. No popup, Qt multi-window, ARM or hardware claim.
