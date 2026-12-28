# Native DWM seat text layout

The optional `[keyboard]` configuration selects committed text for native
GUI-v1 multi-surface clients. It does not change the kernel keyboard ABI,
physical HID key events, compositor shortcuts or legacy single-surface input.
Without a keyboard section, or with `layout = "us"`, DWM preserves the existing
kernel ASCII behavior.

## Select an installed example

The normal DWM and full desktop images ship both fragments:

- `/assets/dwm/keyboard/ru.toml`: Russian ЙЦУКЕН, including Shift and punctuation.
- `/assets/dwm/keyboard/us.toml`: existing US ASCII behavior.

These are **configuration fragments**, not complete desktop profiles or files
that DWM loads automatically. Append the Russian fragment to the complete
active desktop document, replacing any existing `[keyboard]` section and
same-named layout definition rather than duplicating them. The canonical
system document is `/system/share/dwm/default.toml`; a complete user profile
at `/persist/config/dwm.toml` overrides it. Save the complete profile through
existing validated configuration mechanisms and reload the desktop (or restart
its session). To return to US, change `layout = "us"`; retained named maps are
allowed. The default profile is unchanged. The plain Minimal image and compact
Installed DWM profile do not include these examples.

A minimal example of the mapping format is:

```toml
[keyboard]
layout = "ru"

[keyboard.layouts.ru]
key_04 = [0x0444, 0x0424] # physical HID A -> ф / Ф
key_0a = [0x043f, 0x041f] # physical HID G -> п / П
```

Each usage has exactly two Unicode scalar values (normal and Shift). Unmapped
usages keep the kernel's existing ASCII behavior. At most eight named maps
are accepted; names are 1–16 lowercase ASCII letters, digits, underscores or
hyphens. `us` is reserved for the unchanged default behavior. Mappable
physical HID usages are `04..27` and `2c..38`; duplicate keys, invalid or
control scalars, empty maps and an undefined selected map reject the whole
candidate. Existing validation and atomic desktop reload retain the previous
configuration if the new one is rejected.

## Input behavior and qualification

DWM commits a scalar only after an ordinary physical key press or eligible
repeat reaches the currently focused native multi-surface client. Ctrl, Alt
and Super chords do not generate committed text. Existing physical shortcuts
are resolved first, and focus lifecycle continues suppressing held repeats
that began in another focus scope. No text state is retained between key events.

Native x86-64 QEMU qualification used the same actual Qt QLineEdit witness on
the new DWM with Russian and default US, and on the earlier DWM with default
US. Two independently focused native surfaces produced exact text histories;
Shift, Russian ё/Ё/№, Ctrl+A, scoped close and clean process exit were observed.
The new and earlier US histories matched. This is not a full keyboard or IME
claim: no custom-layout CapsLock, AltGr, dead keys, multi-scalar composition,
layout-toggle shortcut/UI, per-window/per-device layout or legacy Russian
input is qualified. The native witness selects each layout at startup; runtime
selection uses the existing complete-document reload path.
