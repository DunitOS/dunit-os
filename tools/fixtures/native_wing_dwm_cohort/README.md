# Explicit private DWM-owned Wing UI developer cohort

This feature is **default OFF** and does not install a stock launcher, replace
an existing desktop service, or authorize a production browser. It is an
isolated candidate for the existing native process, descriptor, GUI-v1 and
network-grant contracts. No syscall, permission/rights, service registry,
generic PID attachment or GUI-v1 layout is changed. The previous direct
PID1 private cohort remains intact under its original feature and catalog.

## Exact activation and ownership

The new init feature `private-wing-dwm-cohort-fixture` only recognizes the
following existing sealed path and exact values (no extra keys or roles):

```toml
# /system/boot-services/native-wing-dwm-cohort.conf
format=1
dwm="/system/libexec/wing-native-dwm"
ui="/system/libexec/wing-native-ui"
web="/system/libexec/wing-native-web"
network="/system/libexec/wing-native-network"
```

All four executable closures must be static native x86-64 ET_EXEC from the
existing sealed `/system/libexec` namespace, without PT_INTERP/PT_DYNAMIC.
There must be no conflicting stock GUI service manifest or registered
normal GUI service/executable/fallback; if present normal services continue
unmodified and the private candidate is refused. If the old private catalog
also exists, both private activations are refused. With no new catalog,
ordinary services and the existing old opt-in fixture follow their original
paths. Installed-system path remains separate. These checks deliberately do
not create a general service launch override. Use a developer Minimal
composition that never packs a conflicting normal GUI manifest for a real
private DWM qualification.

The first native negative run revealed that the logical boot supervisor is
not numeric kernel task ID 1 (the kernel task allocator consumes an earlier
identity). The corrected admission observes the actual current user PID and
existing boot-injected `DUNIT_NET_ROOT` handle rights `RIGHT_NET_CONTROL`,
rejecting ordinary launch state; it does not pretend the numeric PID or rights
query alone attests a NetRoot object. Only the existing later kernel grant
transaction verifies actual NetRoot type and direct-child ownership.
PID1 creates the original four private local packet pairs plus one dedicated
status pair. The actual sealed DWM child starts via existing `SpawnArgs`,
empty replacement environment (no NetRoot, no network grant), only the four
typed initial descriptors 30/31/32/33 plus ordinary stdio. DWM's existing
exclusive seat acquisition still owns display/input. The DWM code must make
all four descriptors CLOEXEC before creating any ordinary clients. Its
one-shot exact launcher entry uses the dedicated `WingCohortLaunch::DwmUi`
variant, not a generic path or PID parameter. The actual DWM child derives
its own PID internally, launches only the sealed UI with the fixed
`--dunit-private-cohort` plus decimal real DWM PID metadata, blank exact
network environment, explicit initial UI 20/21/22 (DWM 30/31/32). Status 33
and all unrelated non-stdio descriptors are not inherited. UI validates the
actual authenticated GUI Bootstrap sender against the expected DWM metadata
using the existing GUI-v1 packet, then participates in its actual SDK
connection. The ordinary SDK and prior direct headless UI argv are unaffected.

PID1 keeps actual direct `Child` ownership of DWM, Web and Network. DWM alone
owns the actual UI child, its GUI Bootstrap, ClientState, window, and wait.
PID1 never waits on or kills a UI by untrusted numeric PID and never hands
Web--Network endpoints to the UI or DWM. The selected auxiliary ids and
private packet protocol remain the earlier exact `WNGC`/`WNGN` role contract.
Only the actual direct Network child may receive the existing scope-2
TCP/DNS grant. No UI, Web or DWM network authority is added.

## Private WGD1 status and timing

`libdunit::private_wing_dwm_fixture` is feature-only. The dedicated typed
packet status wire is exactly 32 bytes, `WGD1`, LE version/op (u16 each),
pid (u32), actual wait kind/code (i32), flags (u32), zero reserved (u64).
No descriptors, paths, grants or process commands are serialized. PIDs are
consistency metadata, not transferable authority. Actual owner and direction
are enforced by the existing private endpoints. Ordinary/unknown or reserved
identities, malformed or duplicate/wrong-order reports fail closed.

- READY: actual PID1-owned DWM PID; SPAWNED: actual DWM-owned UI child PID.
- BOOTSTRAPPED: same UI PID, exact flags=1 only after DWM actually sends the
  original Bootstrap and registers the actual ClientState. This report does
  not itself claim actual UI receipt/render: a separate real SDK+draw gate is
  required for the positive compositor witness.
- REAPED: same authenticated UI PID, actual native wait kind/code, flags=1
  after DWM removes its connection/window/client resources. FAILURE: actual
  negative errno, either no child or the already recorded actual child.
- CANCEL: PID1 requests terminal cancellation only of this one-shot lease
  (same recorded PID consistency metadata or zero if it hasn't been
  reported); DWM acts only on its own actual child. No general kill API.

Separate monotonic deadlines are 60s DWM READY, then 120s selected launch,
15s actual Bootstrap report, and 30s timely WNGC SELECT. Reports are read
before UI control, but **expiry is latched before processing late reports**.
A queued early SELECT cannot launch or grant before genuine Bootstrapped
status. Late reports may preserve actual owner information for cleanup;
never reopen selection. After both actual auxiliary children are obtained,
PID1 again drains actual DWM status, re-observes the real DWM Child, checks
absolute deadline, admitted state and typed UI/report peer-open metadata,
and makes one bounded nonblocking UI-control read immediately before actual
scope-2 grant. Only EAGAIN continues; queued valid RETIRE keeps clean status
and retires the actual children without granting, while duplicate/malformed
packet or EOF refuses grant. This is not an atomic liveness
operation: later owner death/EOF is detected on the subsequent supervision
step and stops the bounded worker cohort. No new kernel contract.

The existing grant ACK and actual auxiliary Child reaps remain required.
The original RETIRED reply means actual auxiliary reaps only, while UI is
still alive. The UI can exit normally after that; otherwise bounded grace
and CANCEL ask its actual DWM owner to retire it. REPORT EOF, timeout or
DWM death cannot prove UI reap. PID1 closes its private endpoints and retires
actual auxiliaries; only the exact matching authenticated DWM real wait and
window-closed report qualifies a UI reap. Without it, report unresolved UI
status, never fabricate a three-role cleanup. DWM is still an actual tracked
PID1 child after a normal one-shot UI completion, and remains the desktop
owner; no private relaunch or broad DWM service restart is added.

## Isolated negative status reports

The deliberately non-compositor `dwm-report-negative.c` uses genuine native
local packet types, the same exact qualified PIC socket facade with grant
cleared, empty environment, no IP authority, and fixed initial DWM
30/31/32/33. It never creates a UI child. Mode 1 deliberately sends a wrong
READY identity and requires actual private CANCEL. PID1 must refuse any
further selection and honestly leave UI status unconfirmed rather than
inventing an authenticated reap. Mode 2 waits for actual CANCEL after the
60s initial deadline, checks native monotonic elapsed and sends its real
late READY, followed by its actual no-child cancellation failure. It must
never reopen selection. Both-catalog, absent and stock-service-conflict
controls are separate. The actual positive DWM/SDK/draw witness is not this
negative executable; never treat it as a production DWM role.

Build the real native feature init with the established target/native Rust
SDK and existing `cargo build --release --target
../../../userspace/x86_64-unknown-none.json -Z build-std=core,alloc -Z
build-std-features=compiler-builtins-mem -Z json-target-spec --features
private-wing-dwm-cohort-fixture` from `userspace/system_apps/init`. Use the
normal fixture toolchains, a separate `CARGO_TARGET_DIR`, and no release
profile mutation. The pure host checks use the real source modules:

```sh
rustc --edition 2021 --test -D warnings tools/fixtures/native_wing_dwm_cohort/policy_host.rs -o /tmp/wing-dwm-policy
/tmp/wing-dwm-policy
rustc --edition 2021 --test -D warnings userspace/system_apps/init/src/cohort_policy.rs -o /tmp/wing-direct-policy
/tmp/wing-direct-policy
python3 tools/gen_abi.py --check
```

`stage-negative-overlays.sh` consumes exact actual pinned artifacts: final
new-feature init and its digest, native stock musl SDK, existing qualified
native PIC facade prefix, exact prior genuine peer-core role ELFs, and exact
prior stock netd overlay. Optional `STOCK_GUI_OVERLAY` refers to an actual
verified stock GUI asset/app composition (the source map checks every
selected file); the stock-conflict case retains its normal service. The
prior static UI witness in DWM-report negatives is a guard input that must
**never launch** in those tests. The old-catalog control instead uses the
unchanged prior actual direct-headless UI fixture. No fake dependency or GUI
role is substituted into the positive selected path.

```sh
export DUNIT_SYSROOT=/path/to/native-stock-sysroot
export DUNIT_POSIX_PIC=/path/to/qualified/facade/system
export INIT_ELF=/path/to/real-feature-init.elf
export INIT_SHA256=exact_native_feature_sha256
export PRIOR_ROLES=/path/to/actual/prior-peer-core/roles
export STOCK_NET_OVERLAY=/path/to/actual/prior-stock-netd-overlay
export STOCK_GUI_OVERLAY=/path/to/actual/prior-stock-GUI-overlay
export OUT_DIR=/path/to/new-negative-fixture-output
bash tools/fixtures/native_wing_dwm_cohort/stage-negative-overlays.sh
```

Use the official DunitOS `tools/qemu_test.py` in a developer Minimal image
with `--config limine_dwm.conf`, explicit exact case overlay/markers, real
E1000 user NIC, and headless TCG. Require the exact case markers and no
forbidden hits; inspect real serial, exit/reap ownership, image payload and
wire evidence. A public network/site, real WPE role, production static
trust or full browser is not established by these bounded tests. Stock
release/installed image behavior must be qualified separately.
