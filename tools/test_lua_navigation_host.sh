#!/usr/bin/env bash
# Exercise the actual isolated C runner, not a mock of the Lua API.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
read -ra units <<< "$(sed -n 's/^LUA_UNITS = //p' Makefile)"
sources=()
for unit in "${units[@]}"; do sources+=("third_party/lua/src/$unit.c"); done
"${CC:-cc}" -O2 -std=c11 -Ithird_party/lua/src userspace/system_apps/dwm_lua/main.c "${sources[@]}" -lm -o "$tmp/runner"
DWM_LUA_LAYOUT_CONTEXT=2,321,190,420,220,220,310 "$tmp/runner" assets/dwm/scripts/tests/geometry-context.lua 1400 800 3 > "$tmp/layout"
grep -Fx 'RECT 2 321 0 420 220' "$tmp/layout"
grep -Fx 'RECT 3 741 0 220 310' "$tmp/layout"
DWM_LUA_EVENT=reload DWM_LUA_WINDOW=0 DWM_LUA_TARGET=0 "$tmp/runner" assets/dwm/scripts/tests/event-navigation.lua 1400 800 0 > "$tmp/event"
for action in focus:next workspace:prev move-workspace:2 toggle-floating; do grep -Fx "COMMAND $action" "$tmp/event"; done
for context in '1,10,20,20' '1,0,20' '1,10,20,' '10,10,20' '1,16385,1'; do
    if DWM_LUA_LAYOUT_CONTEXT="$context" "$tmp/runner" assets/dwm/scripts/columns.lua 800 600 1 > "$tmp/rejected" 2>/dev/null; then
        echo "accepted malformed context" >&2; exit 1
    fi
    test ! -s "$tmp/rejected"
done
printf 'local d=require("dwm"); d.on("reload",function() d.focus("other") end)\n' > "$tmp/bad.lua"
if DWM_LUA_EVENT=reload DWM_LUA_WINDOW=0 DWM_LUA_TARGET=0 "$tmp/runner" "$tmp/bad.lua" 800 600 0 > "$tmp/rejected" 2>/dev/null; then
    echo "accepted unrecognized navigation" >&2; exit 1
fi
test ! -s "$tmp/rejected"
# Legacy standalone layouts still run without the new context.
"$tmp/runner" assets/dwm/scripts/columns.lua 800 600 2 > "$tmp/legacy"
grep -Fx 'RECT 2 400 0 400 600' "$tmp/legacy"
echo 'Lua navigation and layout context regressions passed'

# Drive a persistent native worker using the private compositor requests.
cat >"$tmp/session" <<'SESSION'
SNAP 2
VIEW 22 calc 1 30 40 315 225
VIEW 23 files 0 400 20 240 330
EVENT keybind 0 1 pick
SNAP 2
VIEW 32 terminal 5 0 0 500 350
EVENT window_open 18 2 terminal
STOP
SESSION
DWM_LUA_DAEMON=1 DWM_LUA_SUBSCRIPTIONS=1 "$tmp/runner" assets/dwm/scripts/tests/event-bindings.lua 1 1 0 <"$tmp/session" >"$tmp/keys"
for command in 'window:23:focus' 'window:22:move:3' 'window:32:float'; do grep -Fx "COMMAND $command" "$tmp/keys"; done
grep -Fx 'SUBSCRIPTIONS 32769' "$tmp/keys"
sed '/^STOP$/d' "$tmp/session" >"$tmp/stale"
printf 'SNAP 2\nVIEW 40 calc 1 0 0 400 300\nEVENT keybind 0 2 stale\n' >>"$tmp/stale"
if DWM_LUA_DAEMON=1 "$tmp/runner" assets/dwm/scripts/tests/event-bindings.lua 1 1 0 <"$tmp/stale" >"$tmp/rejected" 2>"$tmp/error"; then echo 'old token accepted' >&2; exit 1;fi
grep -q 'stale window token' "$tmp/error"
! grep -q '^COMMAND workspace:2' "$tmp/rejected"
for line in 'VIEW 1 a 0 0 0 128 128' 'SNAP 10' 'SNAP 1\nVIEW 0 a 1 0 0 128 128' 'SNAP 1\nVIEW 1 a 0 0 0 128 128\nVIEW 1 a 0 0 0 128 128'; do
    if printf '%b\nSTOP\n' "$line" | DWM_LUA_DAEMON=1 "$tmp/runner" assets/dwm/scripts/tests/event-bindings.lua 1 1 0 >"$tmp/rejected" 2>/dev/null; then echo 'malformed snapshot accepted' >&2;exit 1;fi
    test ! -s "$tmp/rejected"
done
printf 'local a=workarea;assert(a.workspace==3 and #a.windows==0);return {rectangles={},animation={duration_ms=0,easing="linear"}}\n' >"$tmp/preflight.lua"
DWM_LUA_LAYOUT_CONTEXT=3 "$tmp/runner" "$tmp/preflight.lua" 800 600 0 >"$tmp/empty"
grep -Fx 'DWM_LUA 1 800 600 0' "$tmp/empty"
echo 'Lua shortcut, snapshot, stale-scope and empty preflight regressions passed'

# Optional snapshot extensions preserve the V8 records accepted above.
cat >"$tmp/floating-session" <<'SESSION'
SNAP 2 10 20 800 600
VIEW 21 calc 3 30 40 315 225 250 180
EVENT keybind 0 1 geometry
SNAP 2 10 20 800 600
VIEW 22 calc 3 100 100 400 300 250 180
EVENT keybind 0 2 resize
SNAP 2 10 20 800 600
VIEW 23 calc 7 110 110 380 280 250 180
EVENT gesture 6 2
SNAP 2 10 20 800 600
VIEW 24 calc 7 220 140 380 280 250 180
EVENT gesture 6 1
STOP
SESSION
DWM_LUA_DAEMON=1 DWM_LUA_SUBSCRIPTIONS=1 "$tmp/runner" assets/dwm/scripts/tests/geometry-gesture.lua 1 1 0 <"$tmp/floating-session" >"$tmp/geometry"
for command in 'window:21:geometry:100:100:400:300' 'window:22:geometry:100:100:380:280' 'window:23:geometry:220:140:380:280';do
 grep -Fx "COMMAND $command" "$tmp/geometry"
done
test "$(grep -c '^COMMAND ' "$tmp/geometry")" = 3
grep -Fx 'SUBSCRIPTIONS 98304' "$tmp/geometry"
for record in 'SNAP 2 10' 'SNAP 2 -1 20 800 600' 'SNAP 2 10 20 800 600\nVIEW 21 calc 3 30 40 315 225 250' 'SNAP 2\nVIEW 21 calc 3 30 40 315 225\nEVENT gesture 0 2' 'SNAP 2\nVIEW 21 calc 3 30 40 315 225\nEVENT gesture 6 5'; do
 if printf '%b\nSTOP\n' "$record"|DWM_LUA_DAEMON=1 "$tmp/runner" assets/dwm/scripts/tests/geometry-gesture.lua 1 1 0 >"$tmp/rejected" 2>/dev/null;then echo "malformed geometry/gesture record accepted" >&2;exit 1;fi
 test ! -s "$tmp/rejected"
done
for record in 'SNAP 2\nVIEW 21 calc 3 30 40 315 225\nEVENT keybind 0 3 reject' 'SNAP 2\nVIEW 21 calc 1 30 40 315 225\nEVENT keybind 0 4 nonfloating';do
 if printf '%b\nSTOP\n' "$record"|DWM_LUA_DAEMON=1 "$tmp/runner" assets/dwm/scripts/tests/geometry-gesture.lua 1 1 0 >"$tmp/rejected" 2>/dev/null;then echo 'invalid geometry produced success' >&2;exit 1;fi
 test ! -s "$tmp/rejected"
done
echo 'Lua floating geometry and WM-owned directional gesture regressions passed'

# Motion is a single, grant-free reload. Keep the SDK and DWM slot IDs in sync.
DWM_LUA_EVENT=reload DWM_LUA_WINDOW=0 DWM_LUA_TARGET=0 \
    "$tmp/runner" assets/dwm/scripts/motion/desktop.lua 1 1 0 >"$tmp/motion"
python3 - "$tmp/motion" <<'PY'
import sys
from pathlib import Path
lines = Path(sys.argv[1]).read_text().splitlines()
assert lines[0] == "DWM_EVENT 2 reload 0 17"
assert lines[-1] == "END"
slots = {}
for line in lines[1:-1]:
    verb, window, slot, effect, duration, prop, start, end, *values = line.split()
    assert verb == "ANIMATE" and window == "0" and 0 < int(duration) <= 2000
    curve = list(map(int, values))
    assert len(curve) == 33 and curve[0] == 0 and curve[-1] == 65535
    assert (int(slot), prop) not in slots
    slots[int(slot), prop] = (effect, int(start), int(end), curve)
assert slots[518, 'none'][0] == slots[525, 'none'][0] == 'genie'
lead, tail = slots[518, 'none'][3], slots[525, 'none'][3]
assert all(a >= b for a,b in zip(lead, tail)) and lead[16] > tail[16]
assert slots[519, 'none'][0] == 'scale'
assert max(slots[516, 'scale'][3]) > 65535
for slot in (516, 520, 522):
    assert slots[slot, 'opacity'][2] == 65535
for slot in (517, 521):
    assert slots[slot, 'opacity'][2] == 0
assert slots[522, 'translation_x'][2] == 0
assert slots[523, 'scale'][2] == slots[524, 'scale'][1] > 65535
PY
