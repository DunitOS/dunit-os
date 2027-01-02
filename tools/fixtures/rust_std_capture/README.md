# Experimental public Rust std pipe and capture witness (stage 10)

This extends the separate [stage-9 process witness](../rust_std_command/README.md)
without changing the historical proofs or production SDK. It first corrects
an existing internal pipe descriptor publication ordering: the owner plans both
vacant slots and installs the fully configured read/write pair in one owner
scope, so a descriptor snapshot cannot observe a half-published pair. Per-slot
CLOEXEC and per-end nonblocking flags are initialized before publication.
Failure to acquire both slots consumes neither, the initial pipe references
are released once, and copyout rollback performs the existing close cleanup.
No new syscall, permissions, format or userspace ABI are introduced.

The native C fixture checks actual pipe2/fcntl/poll and spawn-action ABI,
real CLOEXEC/nonblocking flags, empty nonblocking read, buffered data after
the last writer closes, EOF and EPIPE. Filling the bounded fd table with
one vacancy verifies the native ENFILE refusal and unchanged output slots;
the same vacant descriptor is reusable. This exercises the transactional
failure path, not a general concurrent SMP race qualification.

The Rust adapter uses owning native pipe descriptors, native child-only
dup2 file actions and actual waitpid. It supports `io::pipe`, clone,
Stdio::piped, existing pipe endpoints in stdio and output/wait_with_output.
Only the parent's read ends become temporarily nonblocking; poll drains
both streams fairly until actual EOF. The experimental capture limit is
8 MiB per stream and 16 MiB combined. If a finite child exceeds the limit
or an allocation fails, the adapter continues draining/discarding the data
and reaps the child before returning an error; no successful truncated
output is returned. Fatal read/poll errors close readers and still attempt
wait. No timeout or automatic kill for arbitrary nonterminating children
is promised. The caller must not concurrently manipulate underlying native
descriptors through foreign C.

The independent C and Rust witnesses capture deterministic binary stdout
196613 bytes then stderr 180009 bytes, both larger than the native 64 KiB
pipe capacity. Reading stdout until EOF before stderr would not complete
this workload. Rust additionally checks default stdin EOF, explicit pipes
and wait_with_output, single-stream capture, stdin echo, public pipe and
clone, bounded overflow with actual reaped child exit 56, failure cleanup
and refusal of still-unsupported options. All bytes are verified without
printing captured output to serial. The earlier stage-9 regression is
derived from its exact original source, changing only two assertions
about features that are now supported to still-unsupported Null and File
redirects; the old stage-9 source and proof are untouched.

## Reproduce

Generate the preceding nine overlays according to stage-6 through stage-9
READMEs. Use the same exact pinned host Rust/native SDK input, and build
the kernel with this revision using the normal Makefile flags.

```sh
F="$PWD/tools/fixtures"
# T is the pinned host toolchain, S its rust-src, O a new scratch directory.
python3 "$F/rust_std_capture/make-upstream-overlay.py" --rust-src "$S" \
  --stage9-overlay "$O/9" --output "$O/10"
python3 "$F/rust_std_capture/prepare-private-sysroot.py" --rust-toolchain "$T" \
  --overlay "$O/1" --overlay "$O/2" --overlay "$O/3" --overlay "$O/4" \
  --overlay "$O/5" --overlay "$O/6" --stage7-overlay "$O/7" \
  --stage8-overlay "$O/8" --stage9-overlay "$O/9" \
  --stage10-overlay "$O/10" --output "$O/private"
python3 "$F/rust_std_capture/derive-command-regression.py"
export RUSTC="$O/private/rustc-wrapper.sh"
export CARGO_TARGET_DIR="$O/target" DUNIT_LINK_LOG="$O/link-logs"
# Exact DUNIT_SYSROOT, DUNIT_LLVM_BIN, DUNIT_BUILTINS, DUNIT_LIBUNWIND and offline CARGO_HOME as stage 6.
for manifest in rust_std_capture rust_std_env rust_std_fs rust_std_public; do
  "$T/bin/cargo" -Zbuild-std=std,panic_abort -Zbuild-std-features=compiler-builtins-mem \
    -Zjson-target-spec build --release --bins --offline --locked \
    --target "$O/private/x86_64-unknown-dunit.json" --manifest-path "$F/$manifest/Cargo.toml"
done
OUTPUT="$O/c" "$F/rust_std_capture/build-native-c.sh"
```

With the independent stage-7/8/9 C witnesses, place the four C and seven Rust
ELFs into a test-only Minimal initrd at their names under /app; the derived
`command_regression` ELF is installed as `/app/rust_std_command` to preserve
its self-spawn path. Use the normal tools/qemu_test.py BIOS and UEFI TCG
harness with two CPUs, trusted entropy and capture-and-regression-markers.json.
The independent pair planner host test uses
`rustc --edition=2021 --test tools/test_pipe_pair_slots_host.rs`.

## Scope

Restricted experimental std with actual native pipe and capture subset.
File/null/stdout/stderr redirect variants, active kill, PATH search, full
process ABI and native rustc/Cargo are not qualified. The two-vCPU TCG
guest checks do not replace the required 1/2/4/8-vCPU KVM workload matrix
for general concurrent SMP claims. No production trust or installer change.
