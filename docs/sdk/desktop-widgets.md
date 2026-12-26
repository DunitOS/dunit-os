# Dunit declarative desktop widgets, version 2

A widget is an original native Dunit TOML document, not a Linux/Android
command runner or an OWL language port. Reusable documents can be installed
in /system/share/dwm/widgets or /persist/config/dwm/widgets. The native
runtime chooses a bounded set at boot or the existing explicit desktop
reload. Persistent IDs shadow stock IDs; malformed individual files are
diagnosed and omitted (no execution of a different fallback action).
A candidate set replaces the old set together. Legacy clock/monitor files without a version
declaration remain supported by their pre-existing parser.

Conceptual inspiration: [Omarchy Widgets' public language overview](https://github.com/SimonSchubert/omarchy-widgets/blob/main/docs/LANGUAGE.md).
Dunit implements independent TOML scene trees and the existing desktop policy;
it does not copy that language or grant the command/HTTP capabilities of its
original platform.

## Document

```toml
[widget]
version = 2
root = "card"
enabled = true
x = 20
y = 24
width = 244
height = 158
refresh_ms = 1000

[states.level]
min = 0
max = 100
initial = 25

[nodes.card]
kind = "column"
padding = 10
gap = 8
children = ["memory", "load", "controls"]

[nodes.memory]
kind = "text"
text = "Memory"
source = "memory_percent"
font_px = 15
size = 24

[nodes.load]
kind = "progress"
source = "memory_percent"
size = 8

[nodes.controls]
kind = "grid"
columns = 2
gap = 6
children = ["level", "meter", "reset", "settings"]

[nodes.level]
kind = "slider"
source = "state:level"

[nodes.meter]
kind = "progress"
source = "state:level"

[nodes.reset]
kind = "button"
text = "Reset"
action = "state:level:0"

[nodes.settings]
kind = "button"
text = "Settings"
action = "launch:gui_settings"
```

The parser implements an explicit bounded TOML subset, not a new syntax
and not full TOML. Each accepted document is valid single-line TOML scalars,
named tables and ID arrays. Standard escapes, trailing commas, multiline
strings/arrays and interpolated values are not supported. IDs are
unique ASCII letters/digits/underscore/hyphen, at most 64 bytes.
`x/y` are nonnegative pixels relative to the runtime's usable desktop work
area; dimensions are 24–1024 pixels. The runtime clips the card to the work
area before layout. The outer card appearance is compositor-owned.
`refresh_ms` is bounded from 100 ms through 1 hour; no timer allocates or
runs a command merely because a document sets an interval.

### Nodes

- `row`, `column`: ordered children, optional gap/padding (0–64 px).
  Fixed child size 1–1024 px along the main axis; size 0 shares remaining
  length with other flexible children in proportion to weight (1–100).
  If fixed children cannot all fit, their lengths are reduced proportionally.
- `grid`: equally sized row-major cells, 1–16 columns, gaps/padding. Child
  size/weight do not affect grid slots. All dimensions use integer allocation
  with remainder sharing. Layout returns one rectangle for each reachable
  node, for both painting and hit-testing.
- `text`: literal label and optional data source. `font_px` zero inherits;
  accepted explicit sizes are 1–96. Color accepts `#RRGGBB` or `#AARRGGBB`;
  class is a whitespace-separated bounded list of identifiers.
- `image`: a normalized `/assets/` path ending in SVG, RGBA or BMP.
  Render-side resource policy must bound decoded bytes and reject missing
  or malformed assets at preparation. No arbitrary file reads.
- `progress`: literal number, built-in statistic or named state; min/max
  default 0/100. A named state inherits its bounds unless overridden.
- `slider`: writable numeric local state only; it inherits that state's
  canonical range. It never writes a kernel, system or other app setting.
- `button`: a locally bounded state change (`state:ID:NUMBER`,
  `toggle:ID` for explicitly 0..1 state) or an existing validated desktop
  policy command. Dunit does not add a generic execution primitive.

Optional data sources are `literal`, `memory_percent`, `process_count`,
`uptime_seconds`, `state:ID`, and `lua` (text-only). The statistics come
from the actual existing libdunit system-statistics API; uptime is not local
calendar time. A runtime may deliver Lua text only from its existing
sandboxed event mechanism to active validated widget-text targets, with text
size and color checked atomically. It must not reinterpret source values as
commands, paths or format code. No new socket, HTTP, process, file or scripting
permissions are provided.

## Expanded visual composition (V5)

The same version-2 TOML format remains backwards compatible. The new
layout, data and paint options are independent of any desktop theme:

- `anchor = "top-left" | "top-right" | "bottom-left" | "bottom-right" | "center"`
  in `[widget]`; x/y are offsets from the named work-area anchor and the
  actual card is bounded to the usable display. Previously omitted anchors
  still use top-left.
- `stack` is an ordered overlay container; all children receive the same
  inset rectangle. Combine it with row/column/grid to place a photo,
  translucent label and interactive elements on one surface. Input traverses
  the same topmost-first geometry. `image.fit = "contain" | "cover"` preserves
  aspect ratio, with crop restricted to the allocated cell.
- `align = "start" | "center" | "end"` on text nodes.
- `calendar` is a responsive Gregorian month primitive. `monday_first`
  selects the week origin. Today's date is highlighted; no calendar event
  database is assumed.
- `clock` draws a live analog dial, optional `numbered = true`. Composing
  several clocks with different time offsets produces a world-clock widget.
- Both use the existing native UTC `CLOCK_GET_TIME` service. `timezone_minutes`
  is a validated fixed offset from -720 to +840; no timezone database or
  daylight-saving inference. Text can bind `date`, `weekday`, or `time`.
  Unavailable native data is shown as unavailable, never fabricated.
- `ring` binds the same numeric values as progress, renders a circular meter.
- `check` binds a binary `state:ID`, has an implicit toggle action, and
  gives a reusable checklist control (local state, not a calendar/reminder
  service). No new privileged operation is granted.
- DSS types `Stack`, `Calendar`, `Clock`, `Check`, and `Ring` are available;
  node classes and the root widget class remain independent. Existing
  glass refraction, blur, rounded edges and live backdrop remain compositor
  owned; no theme-specific branch is required.

The private showcase uses independently configured calendar, world clocks,
a checklist, system-statistics card, photo stack, large clock and actual
launcher shortcut. Weather forecasts, music playback controls, reminder
synchronization and package/timeline providers are not faked: they need real
native service contracts (and their own approval if they require new
privileges). Widgets can use the existing sandboxed Lua text channel for
permitted external models, not arbitrary compositor-side network execution.

## Native integration API

Copy `widget_tree.rs` to `userspace/dwm_settings/src/widget_tree.rs`, declare
`pub mod widget_tree`, then use (with the active registry):

```rust
// None => legacy; Some(2) => widget tree; Err => reject malformed version.
let version = document_version(document)?;
let spec = WidgetSpec::parse(name, document,
    |command| dwm_settings::policy::action(command, &apps).is_ok())?;
let placed = spec.layout(Rect { x: 0, y: 0, w: 240, h: 140 });
```

Use the **same** `Placed` geometry for rendering/input, and only invoke checked
actions on an actual interaction. Numeric `State` is local runtime state, not
persisted or shared with unrelated widget documents. `set_state` clamps and
returns false for nonexistent state indices. Malformed individual widget files are omitted, independently of other valid
widgets. A successful reload migrates state only for the same widget/state
ID and unchanged bounds; otherwise the configured initial value is used. Images and font cache belong to the owning
native painter, not this parser.

Maximums per document: 32 KiB, 64 nodes, 8 levels of depth, 16 numeric states,
8 image nodes, 256-byte label, 128-byte resource/action/class. The host must
add a separate maximum active document count, total node count and shared
decoded resource budget; no infinite directory enumeration. Trees reject
cycles, duplicate ownership, dangling or unreachable nodes, unknown fields,
malformed ranges and actions outside the supplied allowlist.

The current scope does not claim arbitrary OWL expression evaluation, embedded
assets, command/HTTP/stream execution, Android data providers, history graphs,
animated conditionals, live data-dependent tree expressions or external
package installation. Their functional counterparts need separate native
capability/data-provider contracts. The parser/layout adds no ABI or kernel
privilege and deliberately does not implement a new language.

## Standalone host test

```sh
rustc --edition 2021 --test widget_tree.rs -o widget-tree-host-test
./widget-tree-host-test
```


## Existing Lua event worker (opt-in)

Add a text node in `/persist/config/dwm/widgets/example.toml`:

```toml
[nodes.value]
kind = "text"
source = "lua"
text = "Waiting"
```

Include that node in the declared root tree. Configure the existing
`[scripts]` events path and enable the existing sandbox. For an eligible
`example.value` node:

```lua
local dwm = require('dwm')
dwm.on('widget::updated', function(event)
    if event.component == 'example.value' then
        dwm.widget.set(event.target, {text='Ready', color=0xffc7eec8})
    end
end)
```

The existing worker's event IDs are stable names and disjoint runtime
numbers; they are remapped after reload. Native sources cannot be
overwritten, identifiers/payloads are validated and rejected responses
do not modify either shell or desktop node state.
