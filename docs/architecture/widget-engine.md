# Native widget engine v5: capability matrix

Scope: reusable DunitOS desktop widgets via TOML documents and the existing
bounded Lua event worker, not a clone of another launcher or a new language.
Feature categories were compared with the upstream [Omarchy Widgets language
overview](https://github.com/SimonSchubert/omarchy-widgets/blob/main/docs/LANGUAGE.md).
Dunit does not depend on Android, an Arch shell, or Owl.

| Capability | Native v5 scope | Limits |
|---|---|---|
| Declarative layout | ID-addressed tree, nested row/column/grid/stack, fixed/weighted sizing, padding/gap, work-area anchors | No scroll, wrapping flow, arbitrary conditionally generated trees yet. |
| Content | Text/alignment, asset images with contain/cover, button, checklist, slider, progress/ring, calendar, analog clock | No arbitrary canvas/shader node, editable text, history graphs, repeat/condition expressions. |
| Reactive values | Local bounded numeric state; state-linked slider and meter, set/toggle actions | No general expression graph, history, arbitrary data transformation. |
| Live data | Native memory allocation, uptime, process count and UTC clock, independently bounded refresh; one shared sample for due widgets | Fixed time offsets only; CPU utilization, battery, media, weather and reminder/calendar storage need native service APIs. No invented measurements. |
| Events/actions | Hit-tested button clicks, captured slider, existing allowlisted desktop commands; Lua widget update/click events and text/color updates | No shell/HTTP/stream execution or arbitrary file access; no new interpreter or global engine privileges. |
| Styling | DSS root/widget/node classes, hover, inherited colors, shape and compositor-owned liquid glass | No arbitrary shader scripts; widget artwork must be a real asset. |
| Reuse | Independent named TOML files, stock + bounded persistent user overrides, explicit reload | No public widget store, package installer, runtime source watcher/automatic file reload; resource errors diagnosed. |
| Validation | Tree/depth/entry/size bounds, no cycles, unknown types/keys/actions rejected; real pure geometry and runtime tests | Host runtime tests use inert I/O/draw stubs, guest QEMU verification is tracked separately. |

The old clock/monitor widget configs remain supported. New local states survive
an explicit reload only for the same widget/state IDs and identical bounds.
Mutations use actual Dunit policy, not arbitrary terminal commands. The
compositor samples real glass backdrops without exposing other app pixels to
Lua or SDK widget authors.
