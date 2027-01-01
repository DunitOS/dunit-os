#!/usr/bin/env bash
# Pure regressions import the same modules used by the kernel and compositor.
set -euo pipefail
cd "$(dirname "$0")/.."
test_dir=$(mktemp -d)
trap 'rm -rf "$test_dir"' EXIT
rustc --edition=2021 --crate-type rlib --crate-name dunit_pointer_abi abi/pointer-input/src/lib.rs -o "$test_dir/libdunit_pointer_abi.rlib"
rustc --edition=2021 --crate-type rlib --crate-name dunit_file_cap_abi abi/file-cap/src/lib.rs -o "$test_dir/libdunit_file_cap_abi.rlib"
rustc --edition=2021 --crate-type rlib --crate-name dunit_style runtime/dunit-style/src/lib.rs -o "$test_dir/libdunit_style.rlib"
for source in tools/test_memory_host.rs tools/test_arm64_elf_plan.rs tools/test_initial_stack.rs tools/test_native_call.rs tools/test_native_mmap.rs tools/test_descriptor_slots.rs tools/test_clock_service.rs tools/test_storage_host.rs tools/test_pci_enumeration_host.rs tools/test_window_session_host.rs tools/test_file_caps_host.rs kernel/tests/com1_stall.rs kernel/tests/i8042_presence.rs kernel/tests/input_geometry.rs kernel/tests/terminal_stdin.rs \
    kernel/src/drivers/keyboard_queue.rs \
    kernel/src/drivers/ps2_wheel.rs \
    kernel/src/drivers/ps2_packet.rs \
    userspace/system_apps/gui_server/src/lua_policy.rs \
    userspace/system_apps/gui_server/src/shell_geometry.rs \
    userspace/system_apps/gui_server/src/window_gesture.rs \
    userspace/system_apps/gui_calc/src/calculator.rs \
    userspace/system_apps/gui_terminal/src/terminal_model_tests.rs \
    userspace/system_apps/gui_server/src/composite.rs \
    userspace/system_apps/gui_server/src/damage_plan.rs \
    tools/test_direct_scanout_history_host.rs \
    userspace/system_apps/gui_server/src/cursor.rs \
    userspace/system_apps/gui_server/src/corner_clip_tests.rs \
    userspace/system_apps/gui_server/src/desktop_widgets_v2_tests.rs \
    userspace/system_apps/gui_server/src/frame_pacing.rs \
    tools/fixtures/scanout_profiler_host.rs \
    userspace/system_apps/gui_server/src/input_lifecycle.rs \
    userspace/system_apps/gui_server/src/window_identity.rs \
    userspace/system_apps/gui_server/src/window_title.rs \
    userspace/system_apps/gui_server/src/window_effects_tests.rs \
    userspace/system_apps/gui_server/src/animation.rs
do
    echo "Testing $source"
    pointer_deps=()
    if [ "$source" = kernel/tests/input_geometry.rs ]; then
        pointer_deps=(--extern "dunit_pointer_abi=$test_dir/libdunit_pointer_abi.rlib")
    fi
    if [ "$source" = tools/test_file_caps_host.rs ]; then pointer_deps=(--extern "dunit_file_cap_abi=$test_dir/libdunit_file_cap_abi.rlib"); fi
    rustc --edition=2021 --test "$source" "${pointer_deps[@]}" --extern "dunit_style=$test_dir/libdunit_style.rlib" -o "$test_dir/regression"
    "$test_dir/regression"
done

# Connection imports and per-surface retained images use real frame validation.
rustc --edition=2021 --crate-type rlib --crate-name gui_protocol_v1 protocols/gui-v1/src/lib.rs -o "$test_dir/libgui_protocol_v1.rlib"
rustc --edition=2021 --test userspace/system_apps/gui_server/src/surface_image.rs --extern "gui_protocol_v1=$test_dir/libgui_protocol_v1.rlib" -o "$test_dir/surface-image"
"$test_dir/surface-image"
rustc --edition=2021 --test tools/test_related_surface_host.rs --extern "gui_protocol_v1=$test_dir/libgui_protocol_v1.rlib" --extern "dunit_style=$test_dir/libdunit_style.rlib" -o "$test_dir/related-surface"
"$test_dir/related-surface"

cargo test --manifest-path runtime/dunit-render/Cargo.toml --test liquid_glass

# Keep boot-only SmokeDone absent from the normal kernel decoder.
rustc --edition=2021 --test --cfg 'feature="boot-smoke-tests"' tools/test_native_call.rs -o "$test_dir/native-call-smoke"
"$test_dir/native-call-smoke"

cargo test --manifest-path runtime/dunit/Cargo.toml --features gui --test settings_editor
# Files now uses the shared SDK editor instead of the removed filename_editor.
cargo test --manifest-path runtime/dunit-widgets/Cargo.toml --test text_input
cargo test --manifest-path runtime/dunit-component/Cargo.toml

bash tools/test_dwm_config_host.sh

rustc --edition=2021 --crate-type rlib --crate-name term_theme runtime/term_theme/src/lib.rs -o "$test_dir/libterm_theme.rlib"
rustc --edition=2021 --test kernel/tests/terminal_display.rs --extern term_theme="$test_dir/libterm_theme.rlib" -o "$test_dir/terminal-display"
"$test_dir/terminal-display"

rustc --edition=2021 --test userspace/system_apps/gui_server/src/shell_motion_tests.rs --extern dunit_style="$test_dir/libdunit_style.rlib" -o "$test_dir/scene-motion"
"$test_dir/scene-motion"
