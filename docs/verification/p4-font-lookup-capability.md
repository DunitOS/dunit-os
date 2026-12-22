# P4 opt-in directory-capability font lookup

The disposable scene uses the existing native Clipboard Files transfer
between two ordinary applications. The source publishes one synthetic
read-only directory. The receiver's lookup never opens an ambient font
path; ordinary window chrome retains its default rendering. Before focus
returns to the receiver, its broker read must be denied with no offer or
payload. Once focused, the
real directory grant is READ|TRANSFER: expansion to WRITE fails, as
does directory lookup on its TRANSFER-only duplicate (EPERM).
This is a blocked read without a READ grant, not a claim that the
clipboard revokes an already delivered handle or that the synthetic
fixtures cannot be read by any other independently authorized app.

The receiver replaces the newly received directory's display string with
a nonexistent name and then discovers the approved child files by the
held capability. It verifies deterministic default and exact preferred
face selection, byte-identical aliases, malformed/candidate filtering,
actual cmap fallback for U+066E, and U+1F600 glyph 5857 with a 22-by-21
alpha mask containing 246 nonzero pixels at 21 px. This is monochrome
outline evidence, not colour emoji, a ZWJ renderer or a shaping claim.
The lookup retains owned parsed font data after the directory handles
close. Both processes must exit normally after the receiver explicitly
clears the broker snapshot. No new rights, default widget or global font
search are involved.

## Native checkpoint, 2026-12-22

Both fixture applications were built offline from OS source
`5b03270b5bf0e22a615341af0f18316b1ab3ccd7` plus this change's unchanged
native sources, using Rust nightly `bd0fb336e` and the locked source
dependencies. Both are static x86-64 ET_EXEC with no interpreter, dynamic
segment or NEEDED libraries. They do not use the packaged SDK or C/musl.

The standard harness and independent serial checker passed on a separate
one-vCPU BIOS QEMU TCG **DWM SDK Terminal** boot. The warm image used the
no-smoke DWM donor from `eedb7c9198e5531dbda0444e3929d3c237a06b01`:
572 unchanged stock paths plus the two fixture ELFs and seven isolated
test files. The kernel, boot configuration, stock fonts and matching
pre-TLS libc/interpreter were unchanged. The two apps are started only by
the disposable startup import, without a new app manifest or default
desktop configuration.

| Verified input or output | SHA-256 |
| --- | --- |
| Developer ISO | `3b7e388436880b8b26f628e979da97de4cb9860747498487508794f6e8ce3e66` |
| Live and embedded installer root archive (each) | `1246e30276b59c298c636ef488fc87699d459f459b7e5ab71e4dc60e75832385` |
| Source app ELF | `d830729a854a0f2a8b3cb41478331ec0f1e88308e7a6f9274da6a506dd546226` |
| Probe app ELF | `5149833374dde1c0cecba5df6fb10df8b6d45e9f98d272c96a28a30977f1ebe6` |
| Stock DejaVu Sans and staged Sans candidate (each) | `6038a160b491e121c1f12c7bccb4a9c8730296e3adc1086a059404ed84b7451c` |
| Stock DejaVu Sans Mono, staged Mono and its alias (each) | `b5babc084554ebdd142fe099d8b7c573ff161738bca913723d3e84f5c3df1c78` |
| Disposable startup import | `0c65799d1316847935b5d7f64da1444b8d30333ea8b3c7307eaebdc54c4d3022` |
| Pre-TLS libc and interpreter (each) | `f15f0df7c6142d0cd871cca1cb7d66896a3082c4bc1626830e48afac505f1f8e` |
| [Scoped V2 markers](../../tools/fixtures/p4-desktop/font_lookup/markers.json) | `861e8be30111718dd3f66284338b66454f3490f214e709548aff447d3bbb18f9` |
| Complete V2 guest serial | `8c26f25b0633ec6c314a5d1294fbb051449f5d879408af0ce7248ee7445c5414` |
| V2 harness result | `0edc382fe3031ce31421399850a65a8ac0883ec780e839d91e31dfc70eebb772` |

The accepted run met all 12 required markers with no forbidden hit. The
separate setup and GUI command results correspond to 211 and 4736 characters
of the same raw serial, respectively. The trace binds source PID 5 to
publication 1 and probe PID 6 to the focused delivery 2. The probe checked
unfocused denial without an offer or payload, failed WRITE escalation,
and actual kernel denial of directory lookup on the TRANSFER-only handle.
It selected the expected faces and monochrome mask, completed delivery,
cleared the snapshot and exited 0; the source also exited 0. The server
reaped both exact PIDs. Setup exited 0 with clean VFS handles.

The first run satisfied the harness markers but **failed** the strict
checker: the empty setup command result left setup output in the GUI
command scope. The V2 manifest waits for desktop applied, setup exit 0
and clean VFS before the GUI command. It changes no other action, marker
gate, executable or authority. A fresh run on the identical frozen ISO
passed both checks; the original V1 result remains rejected.

This is an isolated capability-backed lookup checkpoint, not a Full or
current-pin image test, installed SDK qualification, general font
discovery, colour/ZWJ shaping, KVM or a hardware test.

## Preparation and qualification

On a disposable checkout containing the opt-in font lookup, use the
`stage_rust_probe` helper in [P4 desktop fixtures](p4-desktop-fixtures.md).
Use the source checkout, exact pinned nightly and matching `rust-src`.
Prepare the lock-matched Cargo sources before building; the two probes
do not require an installed SDK, C UI, musl or a C++ runtime. The following
creates a separate overlay and two fixture applications without editing
the base desktop configuration:

```sh
f="$repo/tools/fixtures/p4-desktop/font_lookup"
overlay="$work/font-lookup-overlay"
python3 "$f/stage_assets.py" --font-assets "$repo/assets/fonts" --overlay "$overlay"
mkdir -p "$overlay/app"
for endpoint in source probe; do
  name="p4_font_lookup_$endpoint"
  project="$work/$name"
  stage_rust_probe "$project" "$f/$endpoint.rs" "$name"
  CARGO_TARGET_DIR="$work/font-lookup-target" cargo +nightly build --locked --offline --release \
    --manifest-path "$project/Cargo.toml" --target "$repo/userspace/x86_64-unknown-none.json" \
    -Z build-std=core,alloc,compiler_builtins \
    -Z build-std-features=compiler-builtins-mem -Z json-target-spec
  install -m 755 "$work/font-lookup-target/x86_64-unknown-none/release/$name" "$overlay/app/$name"
  python3 "$repo/tools/check_userspace_elf.py" "$overlay/app/$name"
done
find "$overlay" -type f -print0 | sort -z | xargs -0 sha256sum
```

Record ELF, marker and stock asset hashes when staging a verified DWM SDK
Terminal image. Use only a compatible image in the standard
`tools/qemu_test.py` runner with `--markers-file "$f/markers.json"`,
TCG and stdio QMP. The explicit test import is scoped to the disposable
guest. If an existing image contains another independent DWM catalog,
it must stay byte-identical with its own separate boot/focus markers;
do not change an image allowlist or add an extra pack just to combine
probes. Check the actual embedded assets and exit/resource serial
evidence. Host source type checks alone do not qualify native transfer.

### Offline check of a collected run

Save the actual `--json` result and full serial log from the same standard
harness invocation, in separate files. The strict offline checker requires
the unchanged marker manifest and both actual command output scopes:

```sh
mkdir -p "$RUN"
python3 tools/qemu_test.py --iso "$ISO" --image-profile dwm --accel tcg --cpus 1 \
  --qmp-transport stdio --timeout 360 --boot-timeout 180 --cmd-timeout 180 \
  --workdir "$RUN" --markers-file "$f/markers.json" --json > "$RUN/result.json"
python3 tools/check_p4_font_lookup_guest.py --markers "$f/markers.json" \
  --result "$RUN/result.json" --serial "$RUN/qemu-serial.full.log"
```

The command assumes the DWM composition and SDK Terminal boot
configuration used by the checkpoint. A separately verified Full image
would need its own evidence and matching Terminal and focus contract.
The explicit P4 time budgets allow the existing sequential marker waits
and focus input to finish under load; they do not relax any required or
forbidden marker.

The `setup import-desktop` action must record desktop applied, foreground
exit 0 and clean VFS in its **own** command output before the runner types
`exec /app/gui_server`. The manifest explicitly waits for those three lines
within the setup scope. A trailing GUI capture that happens to include
all the setup lines does not satisfy this contract.

The checker binds a source grant and publication to the distinct recipient's
two reads, one acknowledged delivery, exact completion, clipboard clear and
the same two client reaps. The early Denied reply is not printed as a broker
trace event: the unchanged probe asserts the correlated Denied status plus
no offer or payload. It also checks WRITE escalation fails before emitting
the kernel TRANSFER-only read denial marker. These claims are only in scope
when the exact source and native ELF identities are independently bound to
the packed image. Synthetic host controls do not establish native behavior.
