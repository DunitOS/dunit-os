#!/usr/bin/env bash
# Compile the actual no_std settings library for host-only pure validation.
# The installed catalog is absent; all other OS I/O panics, especially writes.
set -euo pipefail
cd "$(dirname "$0")/.."
test_dir=$(mktemp -d)
trap 'rm -rf "$test_dir"' EXIT
host_target=$(rustc -vV | sed -n 's/^host: //p')
cargo build --manifest-path userspace/dwm_settings/Cargo.toml --target "$host_target" \
    --target-dir "$test_dir/deps" --message-format=json > "$test_dir/artifacts.json"
# Cargo's artifact layout differs between stable and nightly; use its reported
# filenames rather than assuming debug/deps (nightly may use build/*/*/out).
mapfile -t artifacts < <(python3 - "$test_dir/artifacts.json" <<'PY'
import json, sys
from pathlib import Path
records = [json.loads(line) for line in open(sys.argv[1])]
libraries = [r for r in records if r.get('reason') == 'compiler-artifact']
for name in ('libdunit', 'dunit_app_manifest', 'gui_protocol_v1'):
    filenames = [p for r in libraries if r['target']['name'] == name
                 for p in r['filenames']]
    # Pass both code and metadata when Cargo reports split artifacts. Older
    # Cargo versions embed metadata in .rlib and need only that path.
    print(next(p for p in filenames if p.endswith('.rlib')))
    print(next((p for p in filenames if p.endswith('.rmeta')), ''))
print('\n'.join(sorted({str(Path(p).parent) for r in libraries for p in r['filenames']})))
PY
)
links=()
for directory in "${artifacts[@]:6}"; do links+=(-L "dependency=$directory"); done
protocol=(--extern "gui_protocol_v1=${artifacts[4]}")
if [ -n "${artifacts[5]}" ]; then protocol+=(--extern "gui_protocol_v1=${artifacts[5]}"); fi
native=(--extern "native=${artifacts[0]}")
manifest=(--extern "dunit_app_manifest=${artifacts[2]}")
if [ -n "${artifacts[1]}" ]; then native+=(--extern "native=${artifacts[1]}"); fi
if [ -n "${artifacts[3]}" ]; then manifest+=(--extern "dunit_app_manifest=${artifacts[3]}"); fi
cat > "$test_dir/libdunit.rs" <<'RS'
pub use native::{getenv, DirEntry, FileStat, FILE_TYPE_FILE, FILE_TYPE_DIRECTORY,
    ENOENT, EFBIG, EINVAL, EACCES, EEXIST, EIO, ENOSPC, ENOTDIR, EPERM,
    OPEN_READ, OPEN_CREATE, OPEN_WRITE, OPEN_TRUNC,
    KEYMOD_SHIFT, KEYMOD_CTRL, KEYMOD_ALT, KEYMOD_SUPER};
pub fn mkdir(_: &str)->isize {panic!("unexpected I/O")}
pub fn open(_: &str,_:usize)->isize {panic!("unexpected I/O")}
pub fn read(_:usize,_:&mut[u8])->isize {panic!("unexpected I/O")}
pub fn close(_:usize)->isize {panic!("unexpected I/O")}
pub fn write_string(_: &str,_:&str)->Result<(),isize> {panic!("unexpected I/O")}
pub fn write(_:usize,_:&[u8])->isize {panic!("unexpected I/O")}
pub fn fsync(_:usize)->isize {panic!("unexpected I/O")}
pub fn rename(_: &str,_:&str)->isize {panic!("unexpected I/O")}
pub fn unlink(_: &str)->isize {panic!("unexpected I/O")}
pub fn get_pid()->u32 {panic!("unexpected I/O")}
pub fn println(_: &str) {panic!("unexpected I/O")}
pub fn readdir(path: &str,_:&mut[DirEntry])->isize {
    assert_eq!(path,"/system/share/dunit/apps");
    ENOENT
}
pub fn stat(_: &str,_:&mut FileStat)->isize {panic!("unexpected I/O")}
RS
rustc --edition=2021 --crate-type rlib --crate-name libdunit "$test_dir/libdunit.rs" \
    "${native[@]}" "${links[@]}" -o "$test_dir/liblibdunit.rlib"
rustc --edition=2021 --crate-type rlib --crate-name term_theme runtime/term_theme/src/lib.rs -o "$test_dir/libterm_theme.rlib"
rustc --edition=2021 --crate-type rlib --crate-name dwm_settings userspace/dwm_settings/src/lib.rs \
    --extern libdunit="$test_dir/liblibdunit.rlib" --extern term_theme="$test_dir/libterm_theme.rlib" \
    "${protocol[@]}" "${manifest[@]}" \
    -L dependency="$test_dir" "${links[@]}" -o "$test_dir/libdwm_settings.rlib"
# Exercise the real read-only Dunit startup environment, not the host process
# environment. Keep runtime globals confined to this single-thread binary.
cat > "$test_dir/compact-env.rs" <<'RS'
fn main() {
    use std::{ffi::CString, ptr};
    use dwm_settings::compact_desktop::client_selected;

    assert!(!client_selected(), "inherited host environment is not Dunit startup state");
    for (entry, expected) in [
        ("UNRELATED=compact-v1", false),
        ("DUNIT_DESKTOP_RESOURCES=live", false),
        ("DUNIT_DESKTOP_RESOURCES=compact-v1-extra", false),
        ("DUNIT_DESKTOP_RESOURCES=compact-v1", true),
    ] {
        let entry = CString::new(entry).unwrap();
        let envp = [entry.as_ptr().cast(), ptr::null()];
        native::init_runtime(0, ptr::null(), envp.as_ptr());
        let selected = client_selected();
        native::init_runtime(0, ptr::null(), ptr::null());
        assert_eq!(selected, expected, "{entry:?}");
    }
}
RS
rustc --edition=2021 "$test_dir/compact-env.rs" --extern dwm_settings="$test_dir/libdwm_settings.rlib" \
    "${native[@]}" -L dependency="$test_dir" "${links[@]}" -o "$test_dir/compact-env"
DUNIT_DESKTOP_RESOURCES=compact-v1 "$test_dir/compact-env"
DUNIT_ROOT="$PWD" rustc --edition=2021 --test --crate-name dwm_settings userspace/dwm_settings/src/lib.rs \
    --extern libdunit="$test_dir/liblibdunit.rlib" --extern term_theme="$test_dir/libterm_theme.rlib" \
    "${protocol[@]}" "${manifest[@]}" -L dependency="$test_dir" \
    "${links[@]}" -o "$test_dir/unit-tests"
"$test_dir/unit-tests"
for source in userspace/dwm_settings/tests/*.rs; do
    DUNIT_ROOT="$PWD" rustc --edition=2021 --test "$source" \
        --extern dwm_settings="$test_dir/libdwm_settings.rlib" \
        "${protocol[@]}" "${manifest[@]}" -L dependency="$test_dir" \
        "${links[@]}" -o "$test_dir/integration-tests"
    "$test_dir/integration-tests"
done
