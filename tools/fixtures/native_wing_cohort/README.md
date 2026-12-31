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
