#!/bin/bash
set -euo pipefail
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
os="$(CDPATH= cd -- "$here/../../.." && pwd)"
: "${RUSTUP_TOOLCHAIN:=nightly-2026-12-26}"
rustc -Vv | grep -F 'commit-hash: 6f5af70d544a37fcfaffeca6e18b7dd13ba9deaf'
printf '%s  %s\n' \
   1dd526412c11c45485230c7d66f26749fb81ed0f91e68b41d5904a70842a0efa "$os/protocols/gui-v1/src/wire.rs" \
   3e08e5cf1c993feef2109a73a097cdbd39026180e7cffbbda588bef737918c3c "$os/protocols/gui-v1/src/control.rs" \
   99016bcfce389d6ce03df774a1cd0e453604d305e60f450766a3a4b6848fa0d2 "$os/userspace/x86_64-unknown-none.json" | sha256sum -c -
cd "$here"
cargo build --release --target "$os/userspace/x86_64-unknown-none.json" -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Z json-target-spec --locked --offline
bin="$here/target/x86_64-unknown-none/release/related_surface_witness"
python3 "$os/tools/check_userspace_elf.py" "$bin"
sha256sum "$bin"
