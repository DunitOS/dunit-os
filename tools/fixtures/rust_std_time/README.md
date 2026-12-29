# Dunit Rust std PAL stage 2: time

Native Rust x86-64 clocks and duration support, using exact current Dunit
musl ABI and the dedicated Dunit target (`target_os=dunit`,
`target_env=musl`). Uses upstream pinned Rust nightly 2026-12-26
`6f5af70d544a37fcfaffeca6e18b7dd13ba9deaf`; depends on stage-1
`rust_std_pal` raw errno module. No Linux identity, raw Linux syscall alias,
or substitute host clock.

## Source overlay

Generate stage 1 first with its hash-pinned overlay script. Then:

```sh
python3 tools/fixtures/rust_std_time/make-upstream-overlay.py \
  --rust-src /absolute/pinned/rust-src \
  --stage1-overlay /absolute/stage1-overlay \
  --output /absolute/new-stage2-overlay
```

This produces four files with real `std::time` candidate selector,
`SystemTime` implementation and `Instant::now` frontend, plus shared raw
time module. Apply stage 2 after stage 1 in an isolated rust-src checkout.
The raw layer uses the actual target `clock_gettime` C ABI, checks returned
nanoseconds, propagates actual errno on failure, and never substitutes
monotonic time for missing realtime. Because standard `now()` methods are
non-fallible, the candidate wrappers panic with real error information if
native clock sampling fails. Duration arithmetic represents the signed
i64-seconds range with nanoseconds and uses checked i128 arithmetic; it
supports pre-epoch values and exact full-range differences. The relative
sleep helper uses musl `nanosleep`, bounded chunks to avoid overflow in
musl's millisecond/remainder conversion, rejects malformed interruption
remainders, and propagates errors. It is not yet a `std::thread` backend.
Native Dunit sleep currently is not interruptible; the EINTR retry branch
is not qualified by the current ordinary guest test.

Reproduce the witness offline from pinned rust-src and vendor:

```sh
DUNIT_RUST_TOOLCHAIN=/absolute/rustup/toolchains/nightly-2026-12-26-x86_64-unknown-linux-gnu \
DUNIT_MUSL_SYSROOT=/absolute/dunit-musl-sdk \
DUNIT_TIME_OUTPUT=/absolute/new-output-directory \
tools/fixtures/rust_std_time/build-witness.sh
```

The native executable uses the exact raw stage-2 module, actual Rust
`core::time::Duration` and stage-1 errno module; C runtime verifies target
`timespec` size/field offsets/clock selectors and errno constants at
compile time. Real native clock reads are checked by independent C reads
before and after the Rust read. The guest witness was built with pinned
stage-0 core and compiler_builtins archive/metadata pairs and real rustc;
script supports clean offline rebuild. Add `overlay/app/rust_std_time` to
stock boot archive and execute using `tools/rust_std_time_markers.json`.

## Verified narrow qualification (2026-12-29)

Native QEMU BIOS/TCG on exact source-built kernel
`d5b2f9cc5ac157a24132929414e6e201c3fa940e` and rebuilt musl passed:

- Actual native realtime and monotonic clock samples within independent C
  sample brackets; valid nanoseconds and plausible real epoch.
- Invalid clock selector returns EINVAL and preserves caller output.
- Signed pre/post-epoch Duration normalization, checked addition and
  subtraction, invalid timestamp rejection, full Duration::MAX difference,
  overflow refusal at both boundaries.
- Zero-duration helper call and actual `nanosleep` request of 25 ms,
  monotonic elapsed >=25 ms and <=10 s (not an exact latency claim).
- Guest process exited 0, VFS handles clean; all required markers and no
  forbidden markers. Ordinary boot compatibility entropy profile; no
  networking exercised.

| Qualification input/output | SHA-256 |
| --- | --- |
| Dunit musl libc (cd16d84424a4ee360659853b979c895868b6ecfe) | `4c018503f82c25b84898206260c2347ff4b5e54f61a284d550953e2e30b3a138` |
| Source-built Dunit kernel | `74bb69c9736f2eaee754a7a30f4fd22b1288bf39c20af470717110bedfeea87d` |
| Rust staticlib | `a3cf7d78d944d3e6b7c166d083dc2142e2bd6f67fd2f51a4741b561d25aa3932` |
| Native static ELF (four LOADs, 204 symbols) | `56a9a31058d7ccd5bf2880966be1b6a0085c93bfd096da142079df4bb93fc754` |
| Native fixture ISO | `d257de81596f4a9e669b7786fdaebfccca01f88894584963d095cc660708ab62` |

The stage-2 overlay generator succeeded against the exact stage-1 output
and original pinned source. The raw implementation and arithmetic are
native-tested; full upstream `std`, public `std::time` wrapper execution,
`std::thread::sleep`, missing-RTC guest fixture, hardware and AArch64 remain
unqualified. Next stages: platform startup/argv/env, real thread and TLS
contracts, authenticated entropy, file and process interfaces. No claim
that native rustc or Cargo is installed.
