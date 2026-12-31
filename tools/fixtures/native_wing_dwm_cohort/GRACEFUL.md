# Explicit selected DWM graceful retirement

This is private, default-OFF developer selected-role lifecycle, not public
process/socket/GUI ABI. It changes no catalog, ordinary service, kernel
contract, role grant or launch path. It must not be used by old direct
cohorts or stock applications. Legacy WNGC RETIRE (opcode 3) is still
immediate cancellation; the original direct policy/parser is unchanged.

## Application and supervisor contract

The selected real UI must first obtain genuine typed prepare acknowledgments
from both exact existing Web and Network auxiliary roles on their authentic
UI role channels, while still live. The OS does not infer a prepare response
from child liveness. The application must send the private explicit graceful
request before destroying the view/session/control. WNGC 40-byte v1:

- UI sends op6 GRACEFUL_RETIRE with original nonzero distinct selected
  core IDs, both pid fields/status/reserved zero.
- Only a currently Running DWM-owned cohort admits it, with genuine DWM
  Bootstrap registered and reported, actual owner/report/control still open,
  and both original actual direct Children still live. PID1 examines actual
  waits/owner state and starts one absolute **15,000 ms** deadline.
- PID1 returns op7 GRACEFUL_READY with the same core IDs and exact actual
  STARTED PIDs, status/reserved zero. No new grants or children.
- UI sends authentic normal shutdown over each exact role's existing
  control channel. Roles must not equate arbitrary peer EOF with authorized
  normal close. Keep UI control and actual DWM owner live until completion.
- Only actual native Child::try_wait statuses kind0/code0 for both roles,
  before deadline, permit an exact original RETIRED packet (op4, same IDs,
  zero PID/status/reserved). A failed send is not a clean receipt; EAGAIN
  may retry within the original deadline. Existing DWM owner supplies
  actual UI wait and closure independently.
- Any early/duplicate/malformed/unexpected packet, report/control EOF,
  owner failure, timeout, nonzero/fault/wait error fails closed. Legacy
  RETIRE sent during grace is explicit cancellation, not clean status.
  Failure can send original FAILED and nonzero RETIRED while genuinely
  canceling/reaping remaining owned workers. There is no atomic liveness
  guarantee across separate existing syscalls.

The fixture-specific PREPARE/PREPARED and SHUTDOWN packets are actual
native typed endpoint operations; they are **not WebKit IPC**. The SDK
window is the same real two-color DWM draw, not browser output. Full real
WebKit selected-role graceful cleanup must be independently qualified.

## Native test producer

Use the actual pinned current native Dunit musl SDK (libc.a SHA256
`eb29b923b8aa88ef19c141c26805a790a09a7e25929e4aa4237f76b35d2fcd53`),
actual selected-role PIC facade archive
`d084a83b287e9150adede7ef4a42ea5063c04cdd9c07194d5adccaaf2a6155a5`
with its genuine public header, pinned Dunit-PB curl bootstrap helper
`3896f861c53bfc4c33416a8813007e912b4db6d87f2d5549725e1d2d9c442011`,
and established native Rust 1.103.0 (86e1353db) toolchain.

From the OS root, set absolute paths ROOT, SDK, PIC (prefix), PB, OUT
(fresh), BASE (prior exact DWM positive overlay and manifests from
`native_wing_cohort/dwm-ui/stage-fixtures.py`), isolated CARGO_TARGET_DIR;
use one job to avoid competing with WPE:

```sh
export CARGO_BUILD_JOBS=1
F="$ROOT/tools/fixtures/native_wing_cohort"
G="$ROOT/tools/fixtures/native_wing_dwm_cohort"
mkdir -p "$OUT"
rustc --edition 2021 --test -D warnings "$G/graceful_policy_host.rs" -o "$OUT/host-tests"
"$OUT/host-tests"
python3 "$ROOT/tools/gen_abi.py" --check
(cd "$ROOT/userspace/system_apps/init"; cargo build --release \
  --target ../../../userspace/x86_64-unknown-none.json -Z build-std=core,alloc \
  -Z build-std-features=compiler-builtins-mem -Z json-target-spec \
  --features private-wing-dwm-cohort-fixture)
cp "$CARGO_TARGET_DIR/x86_64-unknown-none/release/init" "$OUT/init.elf"
export CC="$ROOT/tools/dunit-native-cc" DUNIT_HOST_CC=gcc
for role in web net net-negative; do
  case "$role" in web) value=2; extra=();; net) value=3; extra=();;
      net-negative) value=3; extra=(-DNEGATIVE_NET_EXIT);; esac
  "$SDK/bin/dunit-cc" -std=c11 -O2 -Wall -Wextra -Werror -I "$PIC/include" \
      -I "$PB/curl" -DWING_ROLE=$value "${extra[@]}" \
      "$F/graceful-role.c" "$PIC/lib/libdunit_posix_sockets.a" -o "$OUT/$role.elf"
done
(cd "$F/graceful-ui"; cargo build --locked --release \
  --target "$ROOT/userspace/x86_64-unknown-none.json" -Z build-std=core,alloc \
  -Z build-std-features=compiler-builtins-mem -Z json-target-spec)
cp "$CARGO_TARGET_DIR/x86_64-unknown-none/release/wing_graceful_ui_fixture" "$OUT/ui.elf"
(cd "$F/graceful-ui"; cargo build --locked --release \
  --target "$ROOT/userspace/x86_64-unknown-none.json" -Z build-std=core,alloc \
  -Z build-std-features=compiler-builtins-mem -Z json-target-spec \
  --features negative-net-exit)
cp "$CARGO_TARGET_DIR/x86_64-unknown-none/release/wing_graceful_ui_fixture" "$OUT/ui-negative.elf"
python3 "$ROOT/tools/check_userspace_elf.py" "$OUT/"*.elf
python3 "$G/stage_graceful.py" --base "$BASE" --out "$OUT" --init "$OUT/init.elf" \
  --ui "$OUT/ui.elf" --ui-negative "$OUT/ui-negative.elf" --web "$OUT/web.elf" \
  --net "$OUT/net.elf" --net-negative "$OUT/net-negative.elf"
```

Replay each exact developer-only overlay (positive, nonzero-network,
legacy-retire) with the official harness. Actual static scope2 NET role
opens/closes TCP and rejects UDP; UI/Web IP authority denied. Retain all
original DWM seat/SDK/draw/actual keyboard input/one-shot closure and
DHCP markers. The negative explicitly exits actual Network1 while Web
is still prepared/live; require actual Web-9 and nonzero terminal
receipt. Legacy replay changes only the candidate init, not original
role binaries, and requires both actual forced -9 statuses.

```sh
python3 tools/qemu_test.py --build --image-profile minimal --config limine_dwm.conf \
 --initrd-overlay "$OUT/$mode-overlay" --markers-file "$OUT/$mode-markers.json" \
 --ready-marker 'gui_server: desktop ready' --forbid-marker WING_COHORT_FIXTURE_FAIL \
 --accel tcg --cpus 2 --mem 1G --qmp-transport stdio \
 --qemu-arg=-nic --qemu-arg=user,model=e1000 --boot-timeout 180 --timeout 420 \
 --cmd-timeout 90 --post-boot-delay 1 --settle 4 --linger 20 --workdir <fresh-harness>
python3 "$G/verify_graceful.py" "$mode" <actual-full-serial> \
 "$OUT/$mode-mapped.ppm" "$OUT/$mode-closed.ppm"
```

Stage script verifies all exact input hashes and existing predecessor file
manifest, static ET_EXEC/NO INTERP,DYNAMIC; it never mutates prior frozen
inputs. Rebuilding different bytes is a new candidate, not an excuse to
drop the hashes. Marker hashes depend on actual screenshot paths. No test
keys, browser/network credentials or binary artifacts are part of this
source patch.

## Observed qualification (x86_64)

The exact feature init
`063c0acd4a519be1aed675dc28eb0b67735e7b6058d2da0600f56f57a5a60a3b`
passed all three actual developer TCG gates, with actual 117-entry embedded
root archives (111 overlay files plus six verified unchanged Minimal entries)
and the same verified kernel. Official harness and independent each exited0.

| Case | Actual Web wait | Actual Network wait | Actual DWM-owned UI wait | Strict result |
|---|---:|---:|---:|---|
| Positive grace | kind0/code0 | kind0/code0 | kind0/code0 | PASS, clean RETIRED |
| Actual nonzero Network | kind0/code-9 | kind0/code1 | kind0/code0 | PASS, failure received, no clean receipt |
| Existing legacy RETIRE | kind0/code-9 | kind0/code-9 | kind0/code0 | PASS, unchanged immediate cancellation |

All three genuine DWM/SDK surfaces were drawn/closed and actual roles
reaped; each has exactly one existing scope2 Network grant and one genuine
ACK, not another grant during close. Pure host policy tests 17/17 and
unchanged ABI check 123/29/11 also pass. Default-OFF and previous feature-only
native init compiled and ELF-checked, no claim of byte identity with the
prior absolute build-path artifacts. Raw logs retain four native unsupported
`__NR_brk` sentinels (1145307140) and compatibility-only AT_RANDOM in each
guest. No TLS/trusted entropy or real WebKit lifecycle/public page result
is asserted here. See `proof-graceful-x86_64.json` for the exact actual
embedded/kernel/ISO/serial/markers/receipt identities. The developer live
root is repacked using the previously verified kernel and six extras;
the inherited installer payload is not paired or qualified.
