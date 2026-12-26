# Liquid Glass material (native DSS / SDK)

One property opts a surface into the shared material:

```dss
Widget { liquid-glass: regular; }
Widget.photo { liquid-glass: clear; }
Widget.flat { liquid-glass: none; }
```

The same property works on DWM panels/components and native retained SDK
views. Geometry, padding, content, and layout stay independent. The preset
supplies refraction, edge profile, highlights, blur and adaptive tint without
hand-writing the individual values. You can still override the normal
background tint, corner-radius/radius, blur-radius/backdrop-blur and the
legacy validated optics properties. A preset caps the tint's opacity so an
ordinary opaque theme color cannot accidentally hide the transmission.
`none` disables the new material; independent normal backgrounds, and
explicit SDK backdrop-blur, remain ordinary stylesheet effects.

Native Rust (standard DSS base layer):

```rust
use dunit::ui::{View, GlassPreset};

let card = View::<()>::column(
    "card", alloc::vec![View::text("value", "Hello")],
).glass(GlassPreset::Regular);
```

The view modifier replaces only its material class. For custom native
pixel painting, `dunit_render::Surface::glass_effect(rect, GlassPreset::Clear,
ink)` applies the same default material to the previously painted pixels.
A shell theme may also choose `$shell-liquid-glass: regular;` for its
geometry-owned popup surfaces; old numeric tokens and old themes remain
valid if the new token is absent/manual.

## Optical model

The bounded CPU implementation is original and shared by Dunit-WM and
dunit-render. For pixels along a rounded bevel, the signed edge distance
gives the surface normal and incidence angle. A fixed-point Snell
transmission calculation computes wavelength-dependent ray displacement
(approximate glass IOR 1.47/1.49/1.51). Schlick Fresnel reflectance increases
toward grazing angles; the renderer bilinearly samples the immutable padded
backdrop for transmitted and nearby reflected colors, never its own output.
A bounded directional light and real pointer position alter the rim;
regular/clear differ in refraction, diffusion and tint. The regular material
adapts tint against the foreground ink using sampled local luminance.
Shapes and damage tracking include the optical sampling halo. No privileged
data, cross-window pixel reads for apps, new ABI or GPU requirement.

This is a screen-space physically motivated approximation, **not** Apple's
proprietary shader. Apple publicly describes real-time light/color,
refraction-like optics, fluid shape interactions, and regular/clear materials
([developer overview](https://developer.apple.com/documentation/SwiftUI/Applying-Liquid-Glass-to-custom-views),
[WWDC25](https://developer.apple.com/videos/play/wwdc2025/219/)).
Dunit has not implemented multi-element liquid merging/morphing, physically
simulated fluid dynamics, global ray tracing or Apple's accessibility
material policies. The native SDK samples only content already drawn inside
its own surface; DWM samples the real compositor backdrop. No arbitrary
access to other applications' pixels is granted.
