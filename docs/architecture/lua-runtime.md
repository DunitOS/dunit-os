# Lua runtime

Dunit ships official unmodified Lua 5.5.1 (24 July 2026) from
[the upstream release](https://www.lua.org/ftp/lua-5.5.1.tar.gz), SHA-256
`1c4b4068d67061f2a2231ad2b5422e77acea1487ea9890f6320af614f4373dce`.
Sources and the original MIT license remain in `third_party/lua/src`; provenance
is in [UPSTREAM.md](../../third_party/lua/UPSTREAM.md). Version changes require
fresh native compatibility tests. Lua 5.5's seeded three-argument lua_newstate
API differs from Lua 5.4.

## Programs and commands

`/system/bin/lua` is the ordinary interpreter with all upstream libraries;
`/system/bin/luac` compiles bytecode. `/app/dwm_lua` is a separate restricted
[desktop worker](desktop.md#lua-layout). All use cross-TCC and native Dunit musl,
producing static native ELF, not host Lua or a Linux ABI replacement.

```text
exec lua -v
exec lua -i
exec lua /path/program.lua
exec luac -o /tmp/program.luac /path/program.lua
exec lua /tmp/program.luac
exec tcc @/system/src/lua/build.rsp
exec /tmp/lua -v
```

Use `-i` to select the REPL explicitly; `os.exit(0)` leaves it. Native libc
recognizes attached PTY descriptors through its ioctl subset and blocking stdio
waits for readiness. No full termios line discipline is implied.

## Build and configuration

Makefile LUA_UNITS/LUA_FULL_UNITS own the source lists for host cross compilation
and on-device response files. `config/lua.h` owns installation defaults.
`tools/pack_initrd.py` installs upstream sources/headers and build.rsp under
`/system/src/lua`; the response file builds `/tmp/lua` with real on-device TCC.
Default source modules live in `/system/share/lua/5.5/` and the current directory.
Upstream LUA_PATH_5_5/LUA_PATH, LUA_CPATH_5_5/LUA_CPATH and init variables keep
standard behavior; package.path remains mutable. Desktop script paths are TOML
policy and are not compiled into the interpreter.

Full Lua includes io/os/package/debug/coroutine/utf8. Dynamic C modules,
unsupported libc calls and unavailable OS facilities return documented errors.
Ordinary file modules, file I/O and bytecode are supported. Do not interpret an
upstream library table as proof of popen/dlopen/signals/networking.

Native musl `dunit_io.h` bounds transfers and handles short I/O and EAGAIN waits;
remove uses native path adapters. These prevent truncated TCC output and broken
fgets. Current fd flags, pipes and spawn actions are documented in the
[native ABI](../../abi/README.md#descriptors-and-spawn). No host math/dl library
is substituted; musl supplies math, locale, allocator and setjmp/longjmp.

## Compatibility probe and isolation

`userspace/ctests/lua_spike.c` creates a fresh state per probe with a 256 KiB
Lua-managed allocation quota, including its allocation headers. C process,
stack and musl bookkeeping lie outside the quota. It tests arithmetic/tables,
protected errors, instruction exhaustion, allocator exhaustion and full release
at lua_close. Its deterministic seed is test data; secure production entropy
is still absent.

The probe registers base/math/string/table; random/randomseed and file-loading,
load and collectgarbage globals are removed. It loads source-only buffers and
exposes no Dunit filesystem/process/GUI/capability host API. The restricted worker
uses separate production limits and exposes fewer functions than this probe.

A count hook checks every 1000 instructions and raises after about 20000 in the
probe. Lua pcall can catch ordinary hook errors; compilation and long C calls
are not preempted. Hooks/heap quotas alone are not hostile-script isolation.
Desktop workers run in separate processes with external monotonic deadlines,
bounded host functions and validated output. Never move synchronous Lua execution
into the compositor or assume a Lua allocator quota limits all process memory.

## Verification

`tools/lua_markers.json` exercises the language probe and actual PTY-launched
worker: columns, monocle, no windows, environment invocation, bad geometry,
missing rectangles, instruction/memory exhaustion, syntax and argument errors.
The parent compares complete output and each child's exit; failures emit a
nonzero status/diagnostic and no partial policy. A timeout kills and reaps the
worker before PTY close. A merged PTY cannot distinguish stdout from stderr.
Inert fixtures live in `/assets/dwm/scripts/tests/` and are explicitly selected.
The runner reads chunks no larger than 4096 bytes with a final overflow check
at the 64 KiB source bound.

`tools/lua_system_markers.json` checks standard libraries, coroutine/UTF-8,
string packing, bytecode, require, file roundtrips, REPL and a complete TCC rebuild
inside Dunit followed by the same library regression. `musl_io` checks more than
200 KiB across write/writev/fwrite/fread and failures. Desktop policy/fallback
uses separate Lua desktop manifests. All native verification uses qemu_test.py;
source inspection and historical passed runs are not a fresh execution.

### Window policy from physical key bindings

In a profile with Lua events enabled, bind a scancode by TOML section id:

```toml
[bindings.collect-tools]
scancode = 34
modifiers = "ctrl+shift"
action = "lua"
```

```lua
local dwm = require("dwm")
local tools = {gui_calc=true, gui_stat=true} -- grouping is script policy
dwm.bind("collect-tools", function(e)
  if e.workspace ~= 1 then return end
  for _,w in ipairs(dwm.windows()) do
    if tools[w.app] then dwm.window.move(w.token, 2) end
  end
end)
```

A physical make is consumed once per press, not on autorepeat or release.
Reserved/modal input paths keep their normal priority. `dwm.on("keybind",fn)`
sees all named bindings through `e.binding`; scripts cannot synthesize a
keybind with `dwm.command`. Handler instruction limits, timeout and queue caps
are unchanged. Callback closures may retain script state until worker reload.

`dwm.windows()` returns fresh ordinary Lua tables in front-to-back order, at most
32 alive, nonminimized windows on the current workspace at dispatch time.
Each table carries an event-local `token`, optional configured `app`,
one-based `workspace`, outer screen `x,y,width,height`, `focused`,
`floating` (detached from automatic layout) and `maximized`.
For a window event, `e.window.token` exists only if that window is visible.
Editing a returned table has no effect on desktop state. Never persist tokens;
reselect from the current snapshot. They are not PIDs or device capabilities.

`dwm.window.focus(token)`, `.float(token)`, `.retile(token)` and
`.move(token,workspace)` target the explicitly selected window without first
stealing focus. A batch of window actions is validated against that snapshot
and current window lifetimes/workspace before *any* changes are made. A stale
window, unknown workspace, second operation after moving the same window away,
or mixing implicit `dwm.command` commands and explicit window actions rejects
the whole batch. Never rely on a fixed workspace count. Existing event names,
API version 2 and legacy command output are unchanged.

Live layout and reload preflight both receive ordered minima and the actual
work area. Candidate preflight uses candidate theme, rule, display and panel
metrics, includes an empty desktop, and rejects undersized returned rectangles
before applying configuration. If visible topology changes while checking, the
probe is discarded and repeated. A workspace containing live windows cannot be
removed by shrinking the configured count. Event preflight checks the script
and wire response only: no commands are committed; runtime authorization and
per-request validation still occur on every callback. There is no native
master/stack/grid policy here, no new gesture device backend, and no read
access to off-workspace windows, application contents, or the filesystem.

### Floating geometry and completed desktop gestures

The event worker can request a floating window's outer rectangle without
encoding a layout policy into the compositor:

```lua
local dwm = require("dwm")
dwm.bind("place-floating", function(e)
  local a = e.workarea
  if not a then return end
  for _,w in ipairs(dwm.windows()) do
    if w.focused and w.floating and not w.maximized
        and a.width >= w.min_width and a.height >= w.min_height then
      local width = math.max(w.min_width, a.width // 2)
      dwm.window.set_geometry(w.token, a.x, a.y, width, a.height)
    end
  end
end)
```

All values are absolute **outer** desktop pixel coordinates, including title
and border. `e.workarea` gives the current usable screen rectangle excluding
reserved panels/docks; new snapshots also expose `w.min_width` and
`w.min_height` including decorations. `dwm.window.resize(token,width,height)`
retains the snapshot position; `dwm.window.set_position(token,x,y)` retains
the snapshot size. These are geometry edits, distinct from
`dwm.window.move(token,workspace)`. A geometry edit is accepted only for an
already floating, nonmaximized window. It must fit the current workarea and
current minimum, the window's geometry must still match its event snapshot,
and the window cannot be in an active move/resize capture. Do not mix geometry
and float/retile for the same window in one callback; duplicate geometry edits
for that window are rejected. An accepted edit cancels existing geometry
tracks on precisely that window; a simultaneous X/Y/Width/Height/Scale or
Translation animation with an explicit geometry edit for the same target
rejects the entire batch before scene mutation. Other-window tracks and
paint-only properties remain independent. Commands on independent windows may
be combined.
All validation occurs before applying any command in the event batch. Once
accepted, normal asynchronous client Configure/re-import rules still apply:
this is not a synchronous transaction with every client.

`dwm.bind_gesture(direction, callback)` attaches a handler for a completed
desktop-manager-owned titlebar drag, in one of four directions: `left`,
`right`, `up`, `down`. A move reports a direction only if the pointer
travels at least 48 px on the dominant axis and that axis is at least 1.5×
the other. This cannot grab raw pointer input, intercept content motion,
change client captures, turn resize into a gesture, or invent trackpad
multitouch. An optional script callback may, for example, place the window on
release:

```lua
dwm.bind_gesture("left", function(e)
  local a = e.workarea
  if not a or not e.window.token then return end
  for _,w in ipairs(dwm.windows()) do
    if w.token == e.window.token and w.floating and not w.maximized
        and a.width // 2 >= w.min_width and a.height >= w.min_height then
      dwm.window.set_geometry(w.token, a.x, a.y, a.width // 2, a.height)
      return
    end
  end
end)
```

The generic `dwm.on("gesture",fn)` receives the same `e.gesture` string.
The handler follows an existing gesture only after the native drag is
finished; cancelled captures and ordinary client motion do not generate it.
There is no global swipe recognition, no multitouch source, no shared
persistent worker memory. Event-worker closures keep state over that worker's
lifetime only. Future shared layout/event data would need an explicit bounded,
typed protocol and lifecycle; a Lua table in one process is not shared
memory. The V8 positional snapshot grammar remains accepted; optional geometry
metadata and the appended gesture subscription bit require a matching
compositor and Lua runner build for the new features.
