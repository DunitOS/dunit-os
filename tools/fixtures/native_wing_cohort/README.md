# Native private Wing cohort fixture (developer only)

This is not a native browser. The opt-in `private-wing-cohort-fixture` init Cargo feature is off by default. It alone enables loading the strict, bounded, archive-backed `/system/boot-services/native-wing-cohort.conf` catalog. Ordinary services and default stock init do not use this private supervisor. No stock catalog, desktop launcher or package is changed.

The actual PID1 fixture supervisor precreates four native `LocalSocketPair` resources and initially inherits only the selected typed endpoints (no later export, ambient registry, generic descriptor transfer or kernel/ABI change). UI FD20 is one private supervisor control endpoint; FD21/22 are UI-side Web/Network controls. Each auxiliary role receives only its own UI control at FD20 and private Web↔Network endpoint at FD21. The private 40-byte LE control shape in `cohort_protocol.h` admits one actual selection with two nonzero distinct WebKit-style core IDs, not user-supplied process IDs, executable paths, fd slots, environment or scopes. Only the genuine selected direct Network role receives the existing scope 2 from PID1. It validates the existing process-local grant and retries actual scoped TCP socket opening only on transient service registration errors until bounded monotonic deadline; it closes that socket before its authenticated kernel-sender ACK. UI/Web have no ambient network grant. PID1 owns and reaps actual children; protocol failure, cancel, member death or deadline retires the cohort, keeping ownership on cleanup error. RETIRED informs the live UI only of actual auxiliary reaping; UI then exits and PID1 observes actual UI reaping.

**Security boundary:** the archive-backed role paths are sealed, but ordinary live `/system/lib` is not an immutable dynamic dependency closure. All fixture roles must be actual static x86-64 ET_EXEC objects without `PT_INTERP` or `PT_DYNAMIC`; the supervisor refuses a genuine dynamic role before any child or grant. This fixture does not authorize dynamic WPE NetworkProcess, alter trust configuration, add capabilities or expose a general launch API. Future real WebKit process/sandbox/session integration and immutable dynamic closure must be qualified separately with explicit policy approval. The existing grant ACK does not imply DNS, Internet or TLS success.

## Build and run

From the DunitOS repository with the native socket coexistence producer change, pinned native toolchain and current Dunit musl submodule:

```sh
export DUNIT_SYSROOT=/absolute/path/to/current/dunit-sysroot
export DUNIT_PB=/absolute/path/to/Dunit-PB
export OUT_DIR=/absolute/path/to/fresh/output
bash tools/fixtures/native_wing_cohort/build.sh
```

The producer executes the actual Rust policy host tests, compiles the opt-in init and genuine stock netd, compiles actual native fixture role ELFs and prepares four separate overlays + exact SHA-256 lists. Its C fixture reuses the already-reviewed pinned cURL native boot-supervisor handshake from Dunit-PB (exact source digest checked) and the actual current opt-in POSIX socket facade. The negative dynamic input uses the genuine native interpreter but must never execute. No test manifest is added to a stock image.

Run each separate mode with the existing official development harness (on a system with normal QEMU firmware search paths):

```sh
for mode in positive malformed absent dynamic-denial; do
  python3 tools/qemu_test.py --build --image-profile minimal \
    --config limine_dwm.conf --initrd-overlay "$OUT_DIR/$mode-overlay" \
    --markers-file "tools/fixtures/native_wing_cohort/$mode-markers.json" \
    --ready-marker '[INIT] start: PID 1 userspace service manager' \
    --accel tcg --cpus 2 --qmp-transport stdio \
    --qemu-arg=-nic --qemu-arg=user,model=e1000 --mem 1G \
    --boot-timeout 180 --timeout 330 --post-boot-delay 1 --settle 4 \
    --linger 10 --workdir "$OUT_DIR/$mode-run"
done
```

The positive mode requires actual private pair framing through all roles, scope-2 Network ACK/TCP open, no UI/Web network authority, exact auxiliary kill/reap and UI exit0, actual roles=3 and clean endpoint closure. Malformed incoming PID must result in only UI actual exit0/roles=1, no Web/Network launch/grant. Absent catalog retains normal stock DHCP and no cohort activity. The real dynamic Network input is refused before launch/grant; stock netd still obtains DHCP. No test makes a real public website request. See [exact feature-enabled guest receipt](proof.json). Host parser tests alone do not attest guest authority or actual process cleanup.

## Exact role replacement environment

Ordinary `Child::spawn_with_actions` deliberately inherits parent environment
values except explicit overrides. It must not be used as a replacement-env
contract. The feature-scoped Wing helper uses the same existing extended
SpawnArgs wire with an exact fixed role environment and fixed endpoint slots;
no arbitrary environment or file-action parameters are exposed. UI/Web have
three empty DUNIT_NET_* entries. Network has the actual spawning PID, scope
bootstrap count 1, empty root and a fixed sealed deliberately absent GIO
module directory. No grant is issued by this helper; the static catalog and
actual PID1 child/grant lifetime remain unchanged.

The producer also prepares `env-poison-overlay`, a separate no-NIC developer
terminal control. An actual ordinary SpawnArgs child first verifies that all
13 arbitrary environment values reached its real kernel entry environment,
then uses the same fixed role helper to spawn three sealed static roles with
actual typed private endpoint pairs. Each checks all of its process-entry
environment values, exact parent PID metadata where relevant, and denied
IPv4/IPv6 creation. The outer launcher checks each actual child exit.

```sh
python3 tools/qemu_test.py --build --image-profile minimal \
  --config limine_minimal.conf --initrd-overlay "$OUT_DIR/env-poison-overlay" \
  --markers-file tools/fixtures/native_wing_cohort/env-probe/markers.json \
  --accel tcg --qmp-transport stdio --qemu-arg=-nic --qemu-arg=none \
  --boot-timeout 180 --timeout 360 --cmd-timeout 120 \
  --workdir "$OUT_DIR/env-poison-run"
```

This only qualifies the fixed private developer launch profile. It does not
change ordinary environment semantics, TLS trust closure, or production
NetworkProcess authorization.

See [actual exact environment replacement receipt](proof-env-2026-12-31.json)
for all five QEMU gates. The producer was independently run successfully:
corrected init, actual active roles, denied dynamic input and both ordinary
environment probe ELFs were byte-identical to their tested counterparts.
The producer's rebuilt genuine stock netd ELF differs from the earlier exact
stock netd in these guest runs; the inert static UI/Web inputs to the dynamic
denial control were from the prior fixture and never launched. The receipt
records both lineages, without claiming a byte-identical whole ISO.

## Exact selected peer core identifier

The selected static private auxiliary application protocol now has exactly
four argv entries: sealed executable path, own nonzero decimal core ID,
literal `20` (the existing UI control descriptor), and the opposite selected
nonzero decimal peer core ID. PID1 obtains both from its already checked
one-shot SELECT and supplies them in role-specific reverse order. Invalid,
equal or reserved IDs fail before spawn. The peer core ID is consistency
metadata, not a kernel PID, handle or capability. UI argv, fixed data FD21,
exact replacement environment, sealed static role guard, grant scope,
authenticated ACK and actual child ownership/reaping are unchanged.

The actual fixture checks the complete selected argv and exchanges the
selected `own:peer` identities through the actual inherited private typed
Web↔Network pair, requiring the opposite exact values. The ordinary poison
control additionally verifies equal/reserved IDs refused by the fixed
role helper, then verifies the valid exact roles and actual denial of IP
authority. See [exact peer-core receipt](proof-peer-core-2026-12-31.json).
These are bounded static developer fixtures, not a real WebKit status
protocol, dynamic NetworkProcess, browser activation or public TLS test.

The unchanged published producer was independently replayed successfully;
all active fixture ELF bytes and the denied dynamic input matched the tested
counterparts. The receipt records the different genuine rebuilt stock netd
and the earlier inert UI/Web files in dynamic denial; it does not claim an
identical whole ISO.
