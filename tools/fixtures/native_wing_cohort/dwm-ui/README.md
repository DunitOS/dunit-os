# Native selected DWM SDK witness (developer-only, default OFF)

This is the actual single DWM-owned selected Wing UI **SDK** fixture; it is not
WebKit, a renderer substitute, browser page or Internet screenshot. The
private cohort starts no app automatically: PID1 owns its exact boot/catalog
and control endpoints; the real compositor owns one deliberately launched UI
direct child, its ordinary GUI-v1 Bootstrap/ClientState and wait/reap. No new
kernel ABI, new GUI-v1 wire, mutable IPC transfer, public attach-to-PID
authority, root network authority or stock GUI service replacement. Required
competing stock/old cohort activations are refused by PID1. Native ordinary
DWM and previous private-viewer feature remain separate.

The exact DWM `private-wing-dwm-cohort-fixture` source belongs to Dunit-WM;
stock default features do not enable it. `private-wing-dwm-cohort-bootstrap-test`
is a distinct test-only opt-in for one fixed ordinary sealed wrong-sender
test child, never the selected browser DWM binary. PID1 and SDK features are
`private-wing-dwm-cohort-fixture`. Only the explicit developer overlay carries
the new catalog; do not add it to release or installed profiles.

## Build exact witness

Use the current tracked dunit-os tree with matching Dunit-WM gitlink, pinned
Rust nightly-2026-12-30 (86e1353db4c8212dfaf83a171a1202b20ee1cbe6),
rust-src, native x86_64-unknown-none target (JSON
99016bcfce389d6ce03df774a1cd0e453604d305e60f450766a3a4b6848fa0d2).
In this directory:
```sh
OS="$(git rev-parse --show-toplevel)"
export CARGO_BUILD_JOBS=1
cargo build --locked --offline --release --target "$OS/userspace/x86_64-unknown-none.json" \
  -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Z json-target-spec
```
Names: `wing_dwm_ui_fixture` and `wing_bootstrap_wrong_sender`. In the actual
DWM submodule use the same target/build flags, twice with
`--features private-wing-dwm-cohort-fixture` and
`--features private-wing-dwm-cohort-bootstrap-test`, retaining each actual
result before the next build overwrites `gui_server`. PID1 exact developer
feature is built in userspace/system_apps/init. Existing scope2 native Web and
Network fixture workers are the unchanged peer-core proof inputs. The stock
DWM shared-buffer bring-up peer and stock netd are actual prior validated
native ELFs, not mocks.

The final selected UI starts with exact sealed argv (path, private role token,
actual parent DWM PID as canonical decimal), replacement blank net env,
ordinary-native launch state, exactly three owned typed packet endpoints
20/21/22 (no other FD ≥3) and direct native IP socket denial. DWM's real
8-byte Bootstrap send and actual registry insertion are reported before
PID1 can act on SELECT; this does not assert SDK receipt. The actual SDK
`Window::connect_private_wing` accepts only the expected kernel-authenticated
real DWM peer and genuine Hello/Welcome/ScreenInfo. It creates a real ARGB
Window and paints two opaque colors by the SDK's `Window::draw`; the actual
frame callback is required. Then exact one-shot WNGC SELECT web101/net102,
actual selected auxiliary packet exchange, real GUI close input,
WNGC RETIRE/actual auxiliary reap reply, actual SDK Disconnect and owned
endpoint close, UI exit0, DWM actual wait/reap after connection/window/client
cleanup and authenticated matching report, PID1 all 3 roles actual closed.
Intentional existing PID1 retirement may report auxiliary normal-kind code
-9; do not infer graceful auxiliary termination from that.

Separate wrong-sender fixture: real DWM spawns a fixed sealed ordinary
`/system/libexec/wing-bootstrap-wrong-sender` with metadata of its actual
owned UI and actual DWM PID, no role FDs or network scope. The helper sends
two unchanged GUI-v1 Bootstraps: forged DWM claim (payload not matching
kernel sender), then valid own authenticated self-claim (sender != selected
expected real DWM). It exits and DWM waits the actual child before the genuine
Bootstrap. Actual selected SDK logs the rejected authenticated self-claim,
then the genuine expected DWM connection and draw/close proof. The first
forged claim is silently rejected by the original sender check; it has no
separate instrumentation success marker. Do not stage the attacker in the
normal selected browser fixture.

## Stage and run

`stage-fixtures.py` accepts explicit actual input ELF and known stock asset/
netd overlay paths, never fetches substitutes. It checks every native role
hash and static ET_EXEC/NO INTERP,DYNAMIC, stages the exact sealed catalog,
ordinary DWM configuration with one Wing launcher index0, no startup app or
competing GUI service/old cohort, and requires exact whole relative file
manifests for the original 111/112-entry overlays. Rebuilding with changed
artifact bytes needs a new reviewed proof, not disabling the hash checks.

```sh
python3 stage-fixtures.py --os-root "$OS" --stock-assets-overlay <actual prior stock DWM assets> \
  --netd-overlay <actual prior stock netd overlay> --out <new-output> \
  --init <actual PID1 ELF> --dwm-positive <actual selected DWM ELF> \
  --dwm-wrong <actual distinct wrong-sender DWM ELF> --ui <actual SDK fixture ELF> \
  --wrong-sender <actual ordinary attacker ELF> --web <actual unchanged Web fixture ELF> \
  --network <actual unchanged Network fixture ELF> --gui-shbuf <actual stock helper ELF>
```

Only the official `tools/qemu_test.py` owns QEMU/QMP. Use an actual developer
Minimal overlay with limine_dwm.conf, real e1000 QEMU network (ordinary DHCP
only; selected Network fixture opens/closes an authorized TCP socket but does
not connect to a public site), exact generated marker set and actual keyboard
actions. Wait real desktop/PID1 READY, Super+Space/Enter, actual SDK
draw+auxiliary replies, QMP screendump, actual Super+Q close prompt, actual
child exit/reap and closure, then try the launcher again; no fallback or
second UI. A 1920x1080 actual screendump is checked by `verify-fixture.py`
for both adjacent exact opaque color regions, actual PID relationships and
one-shot closure; after actual close/relaunch refusal the regions must be
absent. Never deliver these images as native browser/YouTube captures.

```sh
python3 tools/qemu_test.py --build --image-profile minimal --config limine_dwm.conf \
  --initrd-overlay <new-output>/positive-overlay --markers-file <new-output>/positive-markers.json \
  --ready-marker 'gui_server: desktop ready' --forbid-marker WING_COHORT_FIXTURE_FAIL \
  --accel tcg --cpus 2 --mem 1G --qmp-transport stdio \
  --qemu-arg=-nic --qemu-arg=user,model=e1000 --boot-timeout 180 --timeout 420 \
  --cmd-timeout 90 --post-boot-delay 1 --settle 4 --linger 20 --workdir <fresh-harness>
python3 tools/fixtures/native_wing_cohort/dwm-ui/verify-fixture.py positive <actual-full-serial> \
  <actual-mapped.ppm> <actual-closed.ppm>
```
Use analogous separate wrong-sender overlay/markers/verifier mode; original
raw generated marker SHA depends on actual screendump paths. Retain the exact
executed marker and actual embedded root archive/kernel/role hashes plus
full raw serial SHA and captured image SHA. A host timeout, marker failure,
or wrong screenshot is a failure, even if some actual sub-gates passed.
Real native WebKit link/actual page/strict HTTPS/public site's correct visual
content remain separate gates.

## Qualified bounded result

See [proof-x86_64.json](proof-x86_64.json) for exact source/input/ISO/archive/
kernel/marker/serial/QMP checksums. The first ordinary selected DWM attempt
passed independent actual UI lifecycle/color/closure checks, but the **strict
official harness failed** one required DHCP marker (network lease not yet
bound before shutdown); zero forbidden. Replayed the same immutable ISO and
markers/actions with only 20 seconds additional collection after close,
observed actual DHCP lease and exact strict PASS (42 required, 24 forbidden).
Separate wrong-sender DWM fixture strict PASS (45 required, 21 forbidden),
also actual DHCP after close. No native TCP public connection or crypto/TLS
claim; native scope2 worker opened/closed its actual TCP socket and UDP was
denied. Both actual QMP mapped/closed image hashes are identical; actual
selected UI exit0, DWM actual reap with window+connection removed, and
PID1 both auxiliaries reaped. Default and prior private-viewer DWM native
cargo-check pass, not a release-image rebuild claim.
