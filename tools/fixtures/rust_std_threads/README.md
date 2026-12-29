# Dunit Rust std PAL stage 4: native pthread and TLS primitives

The x86-64 native Rust target remains `target_os=dunit`, `target_env=musl`,
not Unix or Linux. Pinned upstream Rust nightly 2026-12-26 rustc commit
`6f5af70d544a37fcfaffeca6e18b7dd13ba9deaf`. Depends on the prior stage-1
raw errno module, stage-2 time and stage-3 CRT startup.

## Exact native contract and qualification

The Rust raw PAL binds the actual musl pthread ABI. On this pinned x86-64 SDK,
pthread_t is an 8-byte pointer in C, pthread_key_t is an unsigned 32-bit value,
pthread_attr_t is 56 bytes aligned 8, pthread_mutex_t is 40 bytes aligned 8,
and pthread_cond_t is 48 bytes aligned 8. The C fixture checks each layout
against actual target headers, native EINVAL/EBUSY constants and the byte-zero
static mutex/condition initializers. The raw operations intentionally remain
unsafe where they require exclusive handle ownership, live TLS keys, correct
lock ownership or stable addresses and lifetimes. No Linux syscall number
is injected, no opaque host libc objects reused, no fake synchronization or
success stubs.

Actual native QEMU qualification ran the same Rust raw source via the exact
native musl CRT on source-built Dunit x86-64 kernel d5b2f9cc5ac157a24132929414e6e201c3fa940e:

- Actual pthread_attr_setstacksize rejects stack size 1 with EINVAL; valid
  2 MiB stack created a genuine native worker with distinct pthread_self.
- Main locks a real mutex; worker observes pthread_mutex_trylock EBUSY, then
  acquires the mutex after release. Both coordinate predicate-based
  pthread_cond_wait/signal/broadcast; actual worker wakes and completes.
  Explicit sched_yield returns success.
- One actual pthread key holds distinct main/worker values. Worker initially
  sees NULL, sets/gets its value, and the destructor re-associates a second
  value, proving two actual musl TSD destructor rounds. Main retains its
  original value and clears/deletes the key after join.
- Real pthread_join returns the worker's pointer token 91, actual native
  thread id 3 is reaped, main process exits 0 and VFS handles are clean.
  No trusted entropy, network, fake host calls or privileges exercised.
- All required QEMU markers and zero forbidden markers.

| Input/output | SHA-256 |
| --- | --- |
| Dunit musl libc (cd16d84424a4ee360659853b979c895868b6ecfe) | `4c018503f82c25b84898206260c2347ff4b5e54f61a284d550953e2e30b3a138` |
| source-built kernel | `74bb69c9736f2eaee754a7a30f4fd22b1288bf39c20af470717110bedfeea87d` |
| Rust staticlib | `496b507c773183d76c1e933f866af2daf8a797f285325720857fe2b5681a0b5b` |
| Native ELF, 58,800 bytes (static ET_EXEC) | `5246f9f038513d0f3571caccf165b86cf86b23a2258c6b1f77eabd92ab9bc621` |
| Final fixture ISO | `4683e21bca50a87cada9ea8aed0c32c171c61ed912ecf677417246c6143386a4` |

## Source and build

Generate stage 1, 2 and 3 pinned overlays in sequence. Then:

```sh
python3 tools/fixtures/rust_std_threads/make-upstream-overlay.py \
  --rust-src /absolute/pinned/rust-src \
  --stage3-overlay /absolute/stage3-overlay \
  --output /absolute/new-stage4-overlay
```

Four files are generated: the raw PAL selector and source plus **unselected**
candidate Rust std thread and OS-key TLS adapter sources. Overlay generation
was checked against the exact stage3 output. The public adapters are not
yet compiled/executed within actual upstream std; do not activate the
thread selector prematurely. Upstream default no_threads synchronization
cannot safely handle native concurrency. Future work must select real OS
key TLS (including racy LazyKey and destructor cleanup), mutex/condition,
rwlock, Once, thread parking, and test the full native std lifecycle.

The witness calls the same raw PAL implementation from a no_std crate using
pinned upstream core/compiler_builtins metadata/archive pairs and real
Rust compiler, then links the actual native musl CRT. Reproducible candidate
offline build script:

```sh
DUNIT_RUST_TOOLCHAIN=/absolute/rustup/toolchains/nightly-2026-12-26-x86_64-unknown-linux-gnu \
DUNIT_MUSL_SYSROOT=/absolute/dunit-musl-sdk \
DUNIT_THREADS_OUTPUT=/absolute/new-output-directory \
tools/fixtures/rust_std_threads/build-witness.sh
```

Add the actual generated static ELF to /app/rust_std_threads and run the
genuine native QEMU test with tools/rust_std_threads_markers.json. The
direct recorded build used prebuilt pinned core/builtins; this wrapper
supports a fully offline fresh Cargo build but was not independently
replayed.

## Limits

Only these raw pthread and TLS behaviors are qualified, not public
std::thread, Rust runtime thread cleanup, arbitrary stack sizes, condvar
timeouts, mutex/rwlock destruction, detached thread kernel reaping,
thread naming/OS id/parallelism discovery, hardware or ARM64. The
candidate thread adapter calls actual pthread_detach, but this operation
requires independent lifetime/reap qualification before selection.
No full Rust std/rustc/Cargo installation claim.
