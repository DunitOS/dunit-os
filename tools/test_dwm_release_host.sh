#!/usr/bin/env bash
# Focused release gate for the actual Lua runner, compositor and shared optics.
set -euo pipefail
cd "$(dirname "$0")/.."
test_dir=$(mktemp -d)
trap 'rm -rf "$test_dir"' EXIT
bash tools/test_lua_navigation_host.sh
rustc --edition=2021 --crate-type rlib --crate-name dunit_style runtime/dunit-style/src/lib.rs -o "$test_dir/libdunit_style.rlib"
for source in lua_policy window_gesture window_effects_tests corner_clip_tests desktop_widgets_v2_tests; do
    echo "Testing $source"
    rustc --edition=2021 --test "userspace/system_apps/gui_server/src/$source.rs" \
        --extern dunit_style="$test_dir/libdunit_style.rlib" -o "$test_dir/regression"
    "$test_dir/regression"
done
cargo test --manifest-path runtime/dunit-style/Cargo.toml --locked --test glass_material
cargo test --manifest-path runtime/dunit-render/Cargo.toml --locked --test liquid_glass
