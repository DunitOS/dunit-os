# Experimental public Rust std on Dunit (stage 6)

The pinned host Rust nightly 2026-12-26 cross-compiles ordinary Rust
`std` applications to the explicit custom Dunit target. This does not select
Linux or generic Unix as the Rust target. It links the exact native static
Dunit CRT, libc, compiler builtins and libunwind using LLD. The public probes
explicitly opt in to Rust's existing `restricted_std` experimental feature;
there is no global override. The production SDK remains `no_std + alloc`.

## Reproduce

Use the exact original Rust nightly with rust-src and its vendor directory,
the native SDK and the recorded LLD/builtins/libunwind inputs. All generated
overlay contents and critical SDK link inputs are pinned by the scripts.
Run the following from the repository root with absolute paths for
`T` (host toolchain root) and `O` (new scratch directory):

```sh
F="$PWD/tools/fixtures"
mkdir "$O"
S="$T/lib/rustlib/src/rust"
python3 "$F/rust_std_pal/make-upstream-overlay.py" --rust-src "$S" --output "$O/1"
python3 "$F/rust_std_time/make-upstream-overlay.py" --rust-src "$S" --stage1-overlay "$O/1" --output "$O/2"
python3 "$F/rust_std_startup/make-upstream-overlay.py" --rust-src "$S" --stage2-overlay "$O/2" --output "$O/3"
python3 "$F/rust_std_threads/make-upstream-overlay.py" --rust-src "$S" --stage3-overlay "$O/3" --output "$O/4"
python3 "$F/rust_std_entropy_exit/make-upstream-overlay.py" --rust-src "$S" --stage4-overlay "$O/4" --output "$O/5"
python3 "$F/rust_std_public/make-upstream-overlay.py" --rust-src "$S" --stage3-overlay "$O/3" --stage4-overlay "$O/4" --stage5-overlay "$O/5" --output "$O/6"
python3 "$F/rust_std_public/prepare-private-sysroot.py" --rust-toolchain "$T" \
  --overlay "$O/1" --overlay "$O/2" --overlay "$O/3" --overlay "$O/4" --overlay "$O/5" --overlay "$O/6" --output "$O/private"
# Export absolute, exact input paths:
# DUNIT_SYSROOT, DUNIT_LLVM_BIN, DUNIT_BUILTINS, DUNIT_LIBUNWIND
export DUNIT_LINK_LOG="$O/link-logs"
export RUSTC="$O/private/rustc-wrapper.sh"
export CARGO_TARGET_DIR="$O/target"
# Use an isolated, pre-populated offline CARGO_HOME.
"$T/bin/cargo" -Zbuild-std=std,panic_abort -Zbuild-std-features=compiler-builtins-mem \
  -Zjson-target-spec build --release --bins --offline --locked \
  --target "$O/private/x86_64-unknown-dunit.json" --manifest-path "$F/rust_std_public/Cargo.toml"
```

The sysroot copy only is patched; no vendored checksum is changed and the host
toolchain is left intact. The three resulting static ELFs belong in a
test-only Minimal initrd at `/app/rust_std_public`, `/app/sync_public`,
`/app/threads_public`. Use the existing `tools/qemu_test.py` against a
non-installing stock Minimal test image with trusted guest entropy, two CPUs,
BIOS and UEFI, and the respective marker file. The native C sync witness is an
independent test of the stage-6 ABI assumptions.

## Scope

Genuine guest execution covers normal `fn main`, allocator, arguments,
trusted hash RNG, wall/monotonic clocks and stdout; real mutexes, condvars with
monotonic timeouts, Once/RwLock, thread-local destructors, thread creation and
join, park/unpark, and an observed detached callback. Observing the detached
callback does not establish a general detached-thread reclamation invariant.
The pthread layout and monotonic timeout assumptions are exercised explicitly
in the C witness. Existing optional legacy libc compatibility probes remain.
No native rustc/Cargo, general file/environment/process/network APIs,
panic unwinding, full POSIX or production Rust std support are claimed.
