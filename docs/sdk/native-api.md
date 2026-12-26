# Native Rust application API

The SDK lives in `runtime/dunit`. It uses `no_std + alloc` and the native
`libdunit` ABI. It is not a Rust std port. Manifest/tooling and GUI manuals describe the implemented application path.
[Native threads and synchronization](threads.md) provide owning workers, mutexes
and condition variables. The [standalone distribution](standalone.md) packages
these same APIs for offline external builds and uses the existing OS checkout
harness for native execution; native GUI frame/resource acceptance is verified.

## Entry point

A native application in `userspace/system_apps/<name>` depends on:

```toml
[dependencies]
dunit = { path = "../../../runtime/dunit" }
```

Its source can be an ordinary safe function:

```rust
#![no_std]
#![no_main]

#[dunit::main]
fn main() -> dunit::Result<()> {
    let text = dunit::fs::read_to_string("/assets/exec-path")?;
    dunit::println!("{}", text)?;
    Ok(())
}
```

`#[dunit::main]` accepts one safe synchronous function without parameters or
generics, returning `dunit::Result<()>`. It supplies the C loader entry,
initializes argv/envp, and installs the panic handler. Ok exits 0; Err prints a
native errno diagnostic and exits 1; panic reports the failure and exits 101.
Entry diagnostics use a bounded UTF-8 buffer, no heap allocation and one
best-effort stderr write: a full/disconnected terminal cannot prevent exit.
Use one generated entry per binary. A dependency must be named `dunit`.

## Available modules

| Module | Current interface |
|---|---|
| `io` | `Read`, `Write`, `BufReader`, stdin/stdout/stderr, formatted output |
| `net` | `Ipv4Addr`, `SocketAddrV4`, `NetGrant`, `TcpStream` (`Read`/`Write`, `connect_host`), `TcpListener` (`bind`, `accept`, `try_accept`), `UdpSocket` (`open`, `bind`), `resolve_ipv4` with blocking/nonblocking modes and timeouts |
| `http` | Bounded HTTP/1.1 & HTTPS `Client` (`get`, `request`, `Method`, `Request`, `Response`, `Limits`, TLS 1.3 via `dunit::rand` and `dunit::cert`) with redirects, `chunked` framing, `gzip`/`deflate` inflation and keep-alive reuse |
| `browser` | Sandboxed `BrowserClient` (`fetch`, `wait_ready`, `wait_restart`, `EndpointInfo`) talking to isolated `browser_netd` via kernel IPC + read-only `SharedFrames` (`DBNT` v1) without ambient socket capabilities |
| `cert` | Versioned read-only X.509 `TrustBundle` / `ManagedStore` (`DCRT` SHA-256 verification, rotation, rollback, PEM import) |
| `rand` | Kernel ChaCha20 CSPRNG (`fill_bytes`, `bytes`, `next_u64`) backed by `SYSCALL_GET_RANDOM` |
| `fs` | Owned `File`, `OpenOptions`, read/write helpers, metadata, seek, sync, rename/remove, directories and cwd |
| `fsck` | Checked read-only native DunitFS recovery report; absent partition remains an error |
| `args` | Owned UTF-8 argument strings from the initialized loader stack |
| `env` | Owned optional environment value; invalid names return EINVAL |
| `time` | Monotonic `Instant`, `Duration`, checked deadlines and blocking sleep |
| `process` | `Child::spawn`, id, kill, try/wait/timeout, cached exit status |
| `pty` | Owned PTY master, explicit argv/env child spawning and bounded pending input |
| `display` | Owned terminal-mode display lease, dimensions, raster present and checked drawing |
| `terminal` | Cursor geometry and nonblocking raw scancodes |
| `canvas` (gui) | Private canvas snapshots and cached configured fonts |
| `window`, `ui` (gui) | Owned native windows, typed controls and shared transfer integration |
| `system` | Checked `SystemStats` facts and caller-buffer terminal diagnostics over existing native authority |
| `event` | Owning event loop over the native heterogeneous wait-set |
| `errno` | Re-export of generated native errno definitions; no copied table |

All fallible operations use `dunit::Result<T>`. `Error::raw_os_error()` is the
negative Dunit errno, and Display/name return its existing ABI name.

## Terminal display

Use `display::Display::acquire()` for terminal-mode viewers and diagnostics that
own the display. The lease closes on drop. `present` accepts exactly
`width * height` packed pixels and submits them with an explicit destination.
The maximum raster is 64 MiB. For desktop applications, use the GUI SDK's
`window` and `canvas` modules. Raw scancodes include key releases.
`terminal::cursor()` returns pixel coordinates and character cell dimensions.

## Streams and files

`Read::read_exact` completes short reads; premature EOF is EIO.
`Write::write_all` completes short writes; zero progress is EIO. Formatting
propagates the original I/O error. `print!`/`println!` return a Result, so use `?`
or handle failure explicitly.

Keep a `BufReader` alive across calls to `read_line`. It preserves subsequent
lines that arrive in the same underlying read, handles split UTF-8 sequences
and long lines, and returns None at clean EOF. A returned line excludes LF;
a final unterminated line is returned once. Invalid UTF-8 returns EINVAL.
Stdin and stdout/stderr wait for readiness through WaitSetWait on EAGAIN;
they do not implement a yield/retry polling loop.
`Stdin::try_read` performs one bounded native read without waiting or prefetching: EAGAIN
means no input yet, and zero means EOF. A PTY shell can keep a one-byte buffer so
submitting a command leaves following input for the child.

File ownership is unique. Drop closes its descriptor once; explicit `close`
reports native close errors. `sync_all` requests the native filesystem flush.
Helpers do not silently truncate reads or discard partial write errors. Open
options reject missing access modes and creation/truncation without write
access. The existing kernel's path, permission and filesystem limits remain in
effect; `/persist` is DunitFS while the root is MemFS.

`fsck::check()` preserves native recovery counters and verdict codes without
repairing metadata. `fsck_dunit` uses this API and retains clean/degraded/
unrecoverable/missing-partition exit codes 0/1/2/3. `dsh` uses SDK streams, files,
environment, facts, PTYs and child cleanup; quoted argv and cooked child input
remain covered by native tests. The shell keeps an 8 KiB queue of submitted
child input, explicitly rejects whole lines when full, and continues servicing
Ctrl-C and terminal EOF while a child stops reading. Ctrl-C also interrupts an
incomplete ESC/CSI sequence and leaves subsequent shell commands unread.
`system::terminal_diagnostic` exposes the existing
validated native gateway, preserving its capability checks and unsupported errors.

## Time and children

`Instant::now` uses the monotonic kernel clock. `sleep(Duration)` blocks through
a wait-set and inherits the current monotonic clock granularity. `Instant::deadline(token)`
creates a timer interest. Durations that cannot be represented as a finite
native nanosecond timeout return EINVAL rather than becoming infinite waits.

`Child::spawn` uses existing native program lookup and SpawnProcess semantics.
`Child::try_wait` probes native nonblocking wait directly. It preserves EAGAIN
as pending, validates the returned PID/status kind and caches only a reaped
status. `ExitStatus::spawn_prepared()` distinguishes a child reaped before running;
that status is neither success nor an ordinary exit code. Blocking waits probe
before subscribing to exit readiness, which does not represent prepared children.
`Child::spawn` does not accept custom argv/env or file actions. Waiting observes
child completion with WaitSetWait, then consumes the actual native wait status
once. Further waits return the cached status. `try_wait` and `wait_timeout` do
not reap a child that is still running; a timed-out child remains owned.
Negative exit codes and faults are distinguished by `ExitStatus`.
Drop does not kill or reap a child; finish its lifecycle explicitly.
`terminate_and_wait` handles a live child and a natural-exit race. `pty::Pty`
spawns with distinct argv/env entries on an owned PTY master; terminal adapters
retain final child output and reap completion once. `PendingInput` preserves
short-write suffixes within its queue and per-service budgets.

## Wait-set

The project owner approved this contract on 26 October 2026. `WaitSetWait`
is syscall 89 in the native ABI manifest.

The `WaitSetWait` syscall has six arguments: interests pointer,
interest count, output pointer, output capacity, relative timeout in monotonic
nanoseconds, and flags (zero). Existing calls remain compatible.

Each call snapshots and registers up to 64 interests. Fixed-width
little-endian records for x86_64:

```text
WaitInterest (32 bytes):
    kind: u32
    interest: u32
    object: u64
    token: u64
    deadline_ns: u64

WaitResult (24 bytes):
    token: u64
    events: u32
    reserved: u32
    data: u64
```

Interest classes:

- IPC: the calling process's existing inbox, without consuming messages.
  `object` is zero; this does not grant access to another process's inbox.
- Descriptor: existing file, pipe or PTY read/write readiness, with error and
  hangup reported independently of requested read/write bits.
- Timer: an absolute monotonic deadline carried in the interest record.
- Process: termination of an existing child process, without reaping it or
  expanding the permissions of the current wait API.

Tokens are caller-supplied opaque identifiers. Return the number of results,
zero on timeout, or an existing negative errno. Zero timeout checks immediately;
an infinite timeout is represented explicitly by the maximum u64 value. Reject
unknown flags/classes, invalid descriptors, non-child processes and invalid
buffers. Require output capacity between interest count and 64 so a ready result cannot
be silently dropped.

Registration and sleep must be atomic with respect to readiness changes. Closing
a watched descriptor must wake with hangup/error; reusing its descriptor number
must not silently switch the watch to another object. Keep output copy faults
recoverable and consume no underlying IPC, file data or child exit status.

The initial primitive is level-triggered and scoped to one blocking call.
Applications cancel a wait by sending a normal message to their own registered
IPC inbox using the existing IPC API. Persistent registration and native edge
tracking remain a separate design step; this implementation does not claim that the
entire M7.1 acceptance gate is complete.

### Implementation and integration

The fixed-width Rust records live once in `abi/wait-set`; the kernel and
`libdunit::wait_set` depend on that crate. `runtime/dunit` starts the native SDK
with an owning `event::EventLoop`; `gui_stat` uses it for inbox readiness and
refresh deadlines. The monitor also uses the typed `ComponentWindow` for rendering.

Kernel checks and wait registration are atomic with readiness changes.
The thread owns a kernel snapshot across syscall restarts: spurious producer
notifications cannot extend a relative timeout, mutate the input interests or
retarget a closed descriptor. Slot binding identities change on dup/reuse.
Pending snapshots are released on completion, copy fault or thread teardown.
Readiness delivery does not retain pipe-end ownership.

`tools/waitset_markers.json` exercises simultaneous pipe/IPC/timer interests,
opaque tokens, repeated level readiness, registration races, IPC cancellation,
spurious wakes, timeout, peer hangup, close/reuse, child exit without reaping,
PTY readiness, permissions and malformed pointers. CI runs the same contract
with TCG before publishing either release image.

### Event bits and limits

Kinds are IPC=1, DESCRIPTOR=2, TIMER=3, PROCESS=4. Event bits are READ=1,
WRITE=2, HANGUP=4, ERROR=8, ELAPSED=16 and EXITED=32. Descriptor subscriptions
accept READ/WRITE (or zero for hangup only); IPC uses READ, timers ELAPSED and
processes EXITED. Irrelevant fields must be zero. Results preserve registration
order, including duplicate tokens. `data` is zero except for EXITED, where its
upper u32 is the existing wait kind and lower u32 is the signed exit code.

An initially invalid fd returns EBADF; an initially non-child pid returns
ECHILD. Closure/reuse after registration returns HANGUP|ERROR on the original
token; a sibling reaping a registered child has the same closure result.
Unknown classes/bits, flags, excessive counts and insufficient capacity return
EINVAL. Bad mappings return EFAULT, including output mappings made read-only
while blocked. No event is consumed on a copy fault.

## Verification

Host contracts: `runtime/dunit/tests/streams.rs`, `entry_data.rs`,
`runtime/dunit-macros`, and `abi/wait-set` record tests. Native contracts:
`tools/sdk_api_markers.json`, `sdk_entry_panic_markers.json`,
`waitset_markers.json`, `sdk_event_loop_markers.json` and `dsh_calc_markers.json`.
The API probe checks a 200,003-byte binary file roundtrip. Empty/error/panic
suites require real failure exits 1/1/101; successful output cannot override them.
All guest execution uses `tools/qemu_test.py`.

## Service manager

`init` uses SDK streams, filesystem helpers, owned `Child` values and monotonic
sleep for provisioning and supervision. Restart/fallback policy and manifest
parsing stay in userspace. Fallback children are retained until completion and
reaped without inheriting the failed service's restart policy.

The service manager retains its own explicit loader entry and panic loop: the
ordinary SDK entry exits on return/error/panic, whereas init must never terminate.
This is an intentional service policy, not a second GUI or application runtime.

## Local resource ownership observations

`dunit::resources::Graph` is an optional, bounded **local** SDK diagnostic view.
Its IDs identify observed wrappers, not kernel handles, file descriptors, PIDs or
object identity. This is not a new capability, authority, resource registry or
system-wide enumeration. Existing SDK calls and POSIX compatibility are unchanged.

```rust
use dunit::{io::Read, resources::{Graph, Ownership, Outcome}};
let graph = Graph::try_new(16)?;
let mut file = graph.open_file("/persist/example.txt")?;
let local = file.id();
let mut bytes = [0; 128];
let count = file.read(&mut bytes)?;
file.close()?;
let snapshot = graph.snapshot()?;
if let Some(id) = local {
    let entry = snapshot.observations.iter().find(|entry| entry.id == id).unwrap();
    assert_eq!(entry.ownership, Ownership::Consumed);
    assert_eq!(entry.outcome, Outcome::CloseConfirmed);
    graph.discard_retired(id); // remove metadata, not a resource
}
```

- `track_file`, `track_child` and `track_pty` accept existing uniquely owned SDK
  values without another syscall. The corresponding constructors delegate to
  the existing native APIs; failures are not registered. `TrackedPty::spawn`
  records the actual successful child construction as derived from that PTY if
  both are observed. `into_inner` transfers the original value back and ends
  graph observation; no raw-number adoption or ID-to-resource lookup exists.
- Graph and tracked owners are explicitly thread-local and cannot outlive the
  borrowed graph. Legacy `File`, `Child` and `Pty` types are unchanged. Metadata
  capacity (0–1024 observations) is reserved at construction. At capacity, a
  successfully opened/spawned resource remains usable (`id() == None`), with
  `Snapshot::missed` recording missing observations. Snapshot allocation may
  fail independently; it does not change any resource.
- A snapshot is latest observed metadata, not an event log or a complete census.
  Explicit `discard_retired` preserves nonreuse of IDs, never closes resources,
  and increments `discarded`; a surviving derived observation may reference
  discarded metadata. A live wrapper cannot be discarded by ID.
- Close confirmation/error records the existing consuming close result; do not
  retry a consumed file number. Normal Drop is `WrapperDropped`, not confirmed
  kernel cleanup. `Child` wait records its actual reaped status (including
  prepared-child status); a successful kill request or wait timeout is not a
  reap. Child Drop does not kill or reap. The last observed outcome remains
  visible after wrapper drop. No graph borrow spans a native call or destructor.

### GUI window and surface observations (`gui` feature)

`Graph::open_window`, `open_window_format`, `open_window_legacy` and
`track_window` own the existing SDK `Window`, with no new compositor request or
protocol object authority. The wrapper provides the existing drawing/event API;
`into_inner` returns the same Window and ends both local observations. This
stage observes raw SDK Window sessions, not every retained component window.

```rust
let graph = dunit::resources::Graph::try_new(16)?;
let mut window = graph.open_window(480, 320)?;
let session = window.id();
let before = window.surface_id();
window.draw(|frame| frame.pixels_mut().fill(0xff183646))?;
let after = window.surface_id(); // can change on actual stale-frame recovery
window.close()?;
let snapshot = graph.snapshot()?;
```

A successful Window construction records `WindowOpenAcknowledged`. An existing
Window's last acknowledged surface phase can be observed when adopted. Surface
nodes derive from the local Window observation, not its raw protocol object ID.
`SurfaceCreateAcknowledged`, `SurfaceConfigureAcknowledged` and
`SurfaceDestroyAcknowledged` correspond to actual matching authenticated
`RESULT` barriers. A stale-CONFIGURE recovery can destroy the old surface and
create a replacement on the same session: old ID becomes `Consumed` only after
its DestroySurface acknowledgement; replacement has a fresh local ID. Ordinary
configure alone doesn't create a new surface ID. A bounded internal ledger is
drained after draw/event calls (including errors); a paint callback can take a
snapshot but it sees the last completed observation, not live protocol traffic.
No extra clock/native operation or allocation runs at the acknowledgement sites.

Successful explicit close records `WindowDisconnectAcknowledged` and, for the
current surface, `SurfaceDisconnectAcknowledged`. That means the existing
Disconnect exchange was accepted; it is **not** a separate DestroySurface
acknowledgement or physical scanout/fence proof. Failed close consumes Window
but does not confirm surface retirement. Drop is best effort, and handoff does
not disconnect the session. Window remains single-threaded and existing gui-v1
once-per-process open/no reconnect semantics are unchanged. Metadata exhaustion
leaves actual drawing and cleanup usable. A ledger gap ends the affected local
observation with `ObservationLost`, never fake retirement; `missed_surface_events`
reports the gap separately from omitted registrations, and an acknowledged final
stage can start a fresh local observation. No raw surface, buffer ID or handle is
exposed through the graph.

### Network owner observations

`Graph::track_net_grant`, `track_tcp_stream` and `track_udp_socket` accept
already-owned existing native SDK values. A `TrackedNetGrant` offers the existing
TCP connect/host/timeout and UDP open/bind operations, with a local `derived_from`
relation on successful returned owners. There is deliberately no graph raw-grant
adoption, new capability creation, widening, transfer or policy; a grant comes from
the existing authorized supervisor workflow. Ordinary non-graph SDK users remain
unchanged. The new consuming `NetGrant::close`, `TcpStream::close` and
`UdpSocket::close` return the existing native local close result once, disarming
best-effort Drop before the call; no retry of a consumed number.

```rust
use dunit::{io::{Read, Write}, net::SocketAddr, resources::Graph};
let graph = Graph::try_new(16)?;
let grant = graph.track_net_grant(existing_owned_grant);
let mut stream = grant.connect_tcp(peer_address)?;
stream.write_all(b"hello")?;
let count = stream.read(&mut response)?;
stream.shutdown_write()?;
stream.close()?;
grant.close()?;
let snapshot = graph.snapshot()?;
```

TCP connect acknowledgement, nonempty read EOF, and accepted write-side shutdown
are separate observed outcomes, not claims about current peer liveness, delivered
bytes or a wire FIN acknowledgement. UDP peer configuration is not a handshake;
a zero-length datagram is never TCP EOF. Native operation errors (including
ordinary nonblocking EAGAIN) and actual stored `take_error` results are observed
without retiring the owner. Successful operations that do not establish another
lifecycle fact retain the previous observed outcome. Timeout and failed
construction never invent a resource node. A `CloseConfirmed` is a local close
result, not proof the peer or netd has already retired all protocol state. Grant
close does not cascade to independent socket descriptors. Snapshot remains latest
local metadata, not network traffic history or a global socket count.

`descriptor()` forwards the existing borrowed SDK number for readiness; it is not
a graph ID or authority to adopt/close that number independently. `into_inner`
returns the original typed owner and ends observation. The wrappers preserve the
existing native read/write/datagram/timeouts and Drop behavior, including when
graph metadata is exhausted. DNS/socket endpoint addresses, payloads, raw grant
numbers and service state are not stored in graph metadata.

Shared mappings, buffer-release/fence events, explicit capability transfers and
service objects are future type-specific adapters, not implicitly observed. Global
identities, inspection, revocation or cross-process subscriptions require separate
native contracts; they are not provided here. ARM64 availability of an underlying
operation depends on the currently supported native process services.
