# P4 typed URI and file-capability fixture

This isolated native Rust ↔ C++20 clipboard scene uses the existing transfer
ABI. It does not expose a wire handle, change ambient filesystem access, add a
MIME type to the ABI, or promise that the broker can revoke a handle it already
delivered. Only synthetic files inside the disposable guest's fresh
`/tmp/p4-typed-transfer` directory are involved.

The Rust source offers an existing read-only file and waits for clipboard
materialization. It then renames that object and creates different bytes at the
former path. The receiver separately requests:

1. Standard `text/uri-list`: one UTF-8 percent-encoded `file:` URI with a CRLF
   terminator, and no file token.
2. A file transfer completed as Cancelled after explicitly closing the received
   token without reading it. A read using that closed token must return EBADF
   and leave its output buffer unchanged. This tests cancellation and local
   custody, not revocation from another recipient.
3. A file transfer that reads the exact original inode bytes through the
   received READ|TRANSFER token, not the current contents of the displayed path.
   The existing transfer client must reject an attempted Move offer from that
   read-only token with EACCES. Copy remains
   allowed. The C++ callback retains only the local token, never borrowed event
   pointers, and closes it immediately after queuing the reply publication.
4. An unfocused Rust clipboard read must be denied by the broker with no
   offer/payload. After deliberate focus, the native receiver verifies the
   reverse copy and its attenuated rights. Duplicating the live read-only grant
   with added WRITE must return the exact EPERM. The receiver then closes its
   handle and clears the clipboard snapshot, waiting for both the clear
   acknowledgment and empty
   state broadcast. Both guest clients must exit zero; the fixture opens
   neither the host clipboard nor the user's files. It deletes both dummy
   files and leaves their empty directory; start a fresh disposable guest again.

Use the same locked native Rust fixture and static C++20 C UI archive build
recipe as the [UTF-8 replay](p4-desktop-fixtures.md), substituting
`files/native.rs` → `/app/p4_rust_typed_files`,
`files/bridge.cpp` → `/app/p4_cxx_typed_files`, and
`files/startup.toml` → `/assets/p4-typed-files/startup.toml`.

Use an independently sealed **Full developer** donor with the ordinary
no-smoke `limine_sdk_terminal.conf` and stock dark theme/fonts. The separate
`dwm` release composition and `limine_test_terminal.conf` smoke kernel are not
substitutes. Use the matching Dunit musl pin and a verified C UI archive
from the same build-source closure, built with the pinned Rust nightly.
The sealed relocated SDK #30's `ad92f02a…` archive is a static C++ link
input; the packed stock Full image keeps its distinct `6d2b21eb…` archive.
LLVM Clang/LLD 23.1.5 links `crt1.o`, `crti.o`, the C++ object, the SDK's
`libdunit_ui.a`, `libc.a` and `crtn.o` in that order. The overlay never
replaces the stock archive or adds libc++, a C++ ABI runtime, a dynamic
loader or shared libraries.
Use the normal native ELF checks for both endpoints and lock the sizes and
SHA-256 of exactly the two ELFs and startup TOML, keyed by their guest paths.

Before booting, verify the actual packed config, kernel, Full image
metadata/assets and complete three-file archive delta directly from the two
ISOs. The kernel SHA comes from the independently recorded ordinary
no-smoke stock build, not from either candidate's embedded ELF. Take the
donor and candidate ISO hashes from their own sealed receipts.

```sh
set -eu
fixtures=tools/fixtures/p4-desktop/files
python3 "$fixtures/verify_image.py" --stock "$stock_iso" \
  --stock-sha256 "$stock_iso_sha256" --stock-no-smoke-kernel-sha256 "$stock_kernel_sha256" \
  --candidate "$candidate_iso" --candidate-sha256 "$candidate_iso_sha256" \
  --overlay-lock "$overlay_lock"
python3 tools/qemu_test.py --iso "$candidate_iso" --image-profile full \
  --accel tcg --qmp-transport stdio --workdir "$new_workdir" --timeout 360 \
  --boot-timeout 180 --cmd-timeout 180 --markers-file "$fixtures/markers.json" \
  --json > "$guest_result"
python3 "$fixtures/verify_guest.py" --markers "$fixtures/markers.json" \
  --result "$guest_result" --serial "$new_workdir/qemu-serial.full.log"
```

The marker manifest waits for Setup to report applied, foreground exit 0 and
clean VFS within its own command output before launching the GUI server. The
raw checker rejects an empty or merged Setup slice even if the global marker
budget passed. The foreground GUI load must precede all GUI and transfer
evidence. The checker ties both broker participants to the kernel exit/wait,
GUI-exit and compositor reap records. It does not require the
resident compositor to exit.

Keep the result JSON outside the fresh work directory. The preflight is
read-only and does not infer a kernel's compile flags from
its boot entry label. The scene keeps the original fixed window geometry and
waits for its typed status/content markers after every action. Native linking
and actual guest success are separate required gates.

Run the manifest, scope and transfer negatives without a guest with
`python3 tools/fixtures/p4-desktop/files/test_verify_guest.py`.

## Recorded native qualification

The V2 run on base `e7454f6` passed under QEMU 10.0.13 TCG (BIOS/Q35,
4 vCPUs, 512 MiB) with `limine_sdk_terminal.conf`. The paired preflight
compared 726 unchanged stock Full archive entries, compiled from
`88f1fcc` with inputs unchanged through `e7454f6`, to 729 candidate entries.
The only additions were the two fixture ELFs linked on base `197bb82` and the
startup TOML.
The static C++ endpoint used the relocated SDK `0fca62f` archive (`ad92f02a…`);
the packaged stock Full archive (`6d2b21eb…`) was not replaced.

The first run (V1) passed the harness's global markers but failed the strict
raw verifier: Setup's command slice was empty and its output appeared in the
GUI slice. The fresh V2 run used the same frozen ISO. It added exactly three
Setup waits and retained all 62 GUI actions. Setup PID 2 applied the config,
exited 0 and reported clean VFS before the GUI loaded. The two ordered,
nonoverlapping raw scopes were `[4352, 4563)` for Setup and `[4563, 11543)` for
the GUI (character offsets). The raw checker linked broker events to Rust
PID 5 and C++ PID 6, C++ read results `0, 6, 0` (OK, Cancelled, OK) and reverse
transfer 6. The fixture verified no token for the URI, denied an unfocused
read, rejected adding WRITE to the read-only capability and rejected Move
in the client with no FileMove request reaching the broker. Both clients exited 0 and were reaped after
the clear. The compositor remained resident. The V1 failure is retained
separately, not counted as a pass.

Exact evidence SHA-256:

```text
Stock Full ISO        fcd30c616fc2aa95c3745ee630a7f84124ae3ea3a3ec7c0f165199c9f5575af3
Typed Full ISO        adcf3e10329c510a1c2b094c8f4f04d440389587069c88ba3303c93bb4d22bc6
Two-ISO result JSON   c422e252069c3e68abff84eea3646936b8c2bed0556681364d0cbc7aafa6aff0
V2 marker manifest    fec9ba9689741271e42979412236a09e8bc53a8c0136b85f8f25afb0e40e5d46
V2 full serial        2d09f62e270f49dea23a087d4146bcc77f7cfbbf54d0c3dda06afe0fb2cf2987
V2 harness JSON       bdeb2da3868cdba6974d48d083a79ef7e70b0c7363d0eebc5005a3f98e8909c6
V2 strict result JSON 2c15779af2c65b4c59013d5f0d3bfe0e912252a855767c8c852704729bb9ceab
V2 raw archive        cf9f1a600fe7ca6b524945852bf32c79338e4dcd35ca2b5a63602b079481b7fd
V1 negative archive   6731fd0d0d30a42aae46fb803fbb704c5e99805efbb0d87470695d9ddd1fc619
```

This qualifies that fixture only. It does not grant ambient or WRITE access,
change desktop defaults, prove retrospective revocation of a delivered
capability, or close the richer clipboard and native file dialog roadmap item.
