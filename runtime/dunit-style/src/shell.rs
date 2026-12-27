//! Validated shared shell paint and geometry values. No runtime fallbacks.
use crate::{Result, StyleError, Tokens};
use alloc::format;

fn invalid(name: &str) -> StyleError {
    StyleError::Unexpected {
        line: 1,
        what: format!("invalid shell token ${}", name),
    }
}
fn integer(tokens: &Tokens, name: &str, min: i32, max: i32) -> Result<i32> {
    let n = tokens.number(name).ok_or_else(|| invalid(name))?;
    if !n.is_finite() || n < min as f32 || n > max as f32 || n != n as i32 as f32 {
        return Err(invalid(name));
    }
    Ok(n as i32)
}
/// Additive shell tokens retain compatibility with older complete profiles.
/// Explicit but invalid declarations still fail validation.
fn optional_integer(tokens: &Tokens, name: &str, min: i32, max: i32, default: i32) -> Result<i32> {
    if tokens.get(name).is_some() { integer(tokens, name, min, max) } else { Ok(default) }
}

/// Integer pixel and alpha parameters for compositor-owned glass. Zero
/// refraction or highlight disables the respective independent optical term.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlassPreset { #[default] Manual, None, Regular, Clear }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlassMaterial {
    pub refraction: i32,
    pub edge_width: i32,
    pub highlight: i32,
    pub preset: GlassPreset,
}

impl Default for GlassMaterial {
    fn default() -> Self {
        Self { refraction: 0, edge_width: 12, highlight: 0, preset: GlassPreset::Manual }
    }
}

fn glass_bounds(name: &str) -> Option<(i32, i32)> {
    match name {
        "glass-refraction" => Some((0, 24)),
        "glass-edge-width" => Some((1, 36)),
        "glass-highlight" => Some((0, 255)),
        _ => None,
    }
}
fn checked_glass_number(name: &str, value: &crate::Value) -> Option<i32> {
    let (min, max) = glass_bounds(name)?;
    let n = value.as_number()?;
    (n.is_finite() && n >= min as f32 && n <= max as f32 && n == n as i32 as f32)
        .then_some(n as i32)
}

/// Reject malformed declarations during stylesheet parsing, rather than
/// quietly changing a requested optical strength during scene preparation.
pub(crate) fn valid_glass_declaration(name: &str, value: &crate::Value) -> bool {
    if name=="liquid-glass" {
        return matches!(value.as_keyword(),Some("none"|"regular"|"clear"));
    }
    glass_bounds(name).is_none() || checked_glass_number(name, value).is_some()
}

impl GlassMaterial {
    pub fn enabled(self) -> bool { self.refraction > 0 || self.highlight > 0 }
    pub const fn preset(preset: GlassPreset) -> Self {
        match preset {
            GlassPreset::Regular=>Self{refraction:19,edge_width:24,highlight:165,preset},
            GlassPreset::Clear=>Self{refraction:24,edge_width:24,highlight:185,preset},
            _=>Self{refraction:0,edge_width:12,highlight:0,preset},
        }
    }
    pub fn physical(self)->bool{matches!(self.preset,GlassPreset::Regular|GlassPreset::Clear)}
    /// Presets provide a full material, manual profiles retain old defaults.
    /// Explicit standard blur/radius declarations can still override these.
    pub fn blur_radius(self,fallback:i32)->i32 {
        match self.preset{GlassPreset::Regular=>9,GlassPreset::Clear=>2,GlassPreset::None=>0,_=>fallback}
    }
    pub fn tint_argb(self,color:u32)->u32 {
        let cap=match self.preset{GlassPreset::Regular=>145,GlassPreset::Clear=>70,_=>255};
        ((color>>24).min(cap)<<24)|(color&0xffffff)
    }
    pub fn radius(self,fallback:i32)->i32{
        if self.physical(){fallback.max(18)}else{fallback}
    }
    /// Components opt in individually. Defaulting to off prevents applying
    /// optics repeatedly on top of a refractive parent, especially for text.
    pub fn from_style(style: &crate::Style) -> Self {
        Self::default().with_style(style)
    }
    /// Resolve already-validated component/panel style declarations over the
    /// global fallback. Also guards direct callers of Style::set, which do not
    /// pass through the document parser.
    pub fn with_style(self, style: &crate::Style) -> Self {
        let base=match style.keyword("liquid-glass") {
            Some("regular")=>Self::preset(GlassPreset::Regular),
            Some("clear")=>Self::preset(GlassPreset::Clear),
            Some("none")=>return Self::preset(GlassPreset::None),
            _=>self,
        };
        let get = |key| style.get(key).and_then(|v| checked_glass_number(key, v));
        Self {
            refraction: get("glass-refraction").unwrap_or(base.refraction),
            edge_width: get("glass-edge-width").unwrap_or(base.edge_width),
            highlight: get("glass-highlight").unwrap_or(base.highlight),
            preset:base.preset,
        }
    }
}
fn argb_color(tokens: &Tokens, name: &str) -> Result<u32> {
    let c = tokens.color(name).ok_or_else(|| invalid(name))?;
    Ok((c.a as u32) << 24 | (c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32)
}
fn color(tokens: &Tokens, name: &str) -> Result<u32> {
    let packed = argb_color(tokens, name)?;
    if packed >> 24 != 255 {
        return Err(invalid(name));
    }
    Ok(packed)
}

fn compatible_color(tokens: &Tokens, name: &str, fallback: u32, opaque: bool) -> Result<u32> {
    if tokens.get(name).is_none() {
        Ok(fallback)
    } else if opaque {
        color(tokens, name)
    } else {
        argb_color(tokens, name)
    }
}

macro_rules! visuals {
    ($($field:ident: $token:literal, $min:expr, $max:expr;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct Visuals {
            $(pub $field: i32,)*
            pub glass_preset: GlassPreset,
            pub glass_refraction: i32,
            pub glass_edge_width: i32,
            pub glass_highlight: i32,
            /// 255 preserves legacy opaque titlebars; lower values opt in.
            pub title_glass_alpha: i32,
            pub cursor_outline: u32,
            pub cursor_fill: u32,
            pub toggle_knob: u32,
            pub shadow_color: u32,
            pub command_menu_min_width: i32,
            pub command_menu_min_row_height: i32,
            pub command_selected_text: u32,
            pub qs_track_color: u32,
            pub widget_button_alpha: i32,
            pub widget_button_hover_alpha: i32,
            pub widget_track_alpha: i32,
            pub widget_accent_text: u32,
            pub widget_check_empty: u32,
        }
        impl Visuals {
            pub fn from_tokens(tokens: &Tokens) -> Result<Self> {
                let value = Self {
                    $($field: integer(tokens, $token, $min, $max)?,)*
                    glass_preset: match tokens.get("shell-liquid-glass") {
                        None=>GlassPreset::Manual,
                        Some(value)=>match value.as_keyword(){
                            Some("regular")=>GlassPreset::Regular,
                            Some("clear")=>GlassPreset::Clear,
                            Some("none")=>GlassPreset::None,
                            Some("manual")=>GlassPreset::Manual,
                            _=>return Err(invalid("shell-liquid-glass")),
                        },
                    },
                    glass_refraction: optional_integer(tokens, "shell-glass-refraction", 0, 24, 0)?,
                    glass_edge_width: optional_integer(tokens, "shell-glass-edge-width", 1, 36, 12)?,
                    glass_highlight: optional_integer(tokens, "shell-glass-highlight", 0, 255, 0)?,
                    title_glass_alpha: optional_integer(tokens, "shell-title-glass-alpha", 0, 255, 255)?,
                    cursor_outline: color(tokens, "shell-cursor-outline")?,
                    cursor_fill: color(tokens, "shell-cursor-fill")?,
                    toggle_knob: color(tokens, "shell-toggle-knob")?,
                    shadow_color: color(tokens, "shell-shadow-color")?,
                    // Older installed shell profiles may lack the additive
                    // tokens; derive their values from that profile's existing,
                    // validated shared palette and metrics, never private paint
                    // constants. Current stock profiles define each explicitly.
                    command_menu_min_width: optional_integer(tokens, "shell-command-menu-min-width", 1, 1024,
                        integer(tokens, "shell-group-list-width", 1, 1024)?)?,
                    command_menu_min_row_height: optional_integer(tokens, "shell-command-menu-min-row-height", 1, 1024,
                        integer(tokens, "shell-group-row-height", 1, 1024)?)?,
                    command_selected_text: compatible_color(tokens, "shell-command-selected-text",
                        color(tokens, "shell-toggle-knob")?, true)?,
                    qs_track_color: compatible_color(tokens, "shell-qs-track-color",
                        (color(tokens, "shell-toggle-knob")? & 0x00ff_ffff)
                            | ((integer(tokens, "shell-qs-shadow-alpha", 0, 255)? as u32) << 24), false)?,
                    widget_button_alpha: optional_integer(tokens, "shell-widget-button-alpha", 0, 255,
                        integer(tokens, "shell-effects-menu-alpha", 0, 255)?)?,
                    widget_button_hover_alpha: optional_integer(tokens, "shell-widget-button-hover-alpha", 0, 255,
                        integer(tokens, "shell-hover-alpha", 0, 255)?)?,
                    widget_track_alpha: optional_integer(tokens, "shell-widget-track-alpha", 0, 255,
                        integer(tokens, "shell-effects-panel-alpha", 0, 255)?)?,
                    widget_accent_text: compatible_color(tokens, "shell-widget-accent-text",
                        color(tokens, "shell-toggle-knob")?, true)?,
                    widget_check_empty: compatible_color(tokens, "shell-widget-check-empty",
                        (argb_color(tokens, "shell-taskbtn")? & 0x00ff_ffff)
                            | ((integer(tokens, "shell-effects-menu-alpha", 0, 255)? as u32) << 24), false)?,
                };
                value.validate()?;
                cursor_source(tokens)?;
                Ok(value)
            }
        }
    };
}
visuals! {
    startup_origin_x: "shell-startup-origin-x", 0, 16384;
    startup_origin_y: "shell-startup-origin-y", 0, 16384;
    startup_step_x: "shell-startup-step-x", 0, 1024;
    startup_step_y: "shell-startup-step-y", 0, 1024;
    group_preview_columns: "shell-group-preview-columns", 1, 8;
    group_preview_rows: "shell-group-preview-rows", 1, 8;
    component_raster_min: "shell-component-raster-min", 1, 256;
    shadow_offset: "shell-shadow-offset", 0, 1024;
    layer_shadow_alpha: "shell-layer-shadow-alpha", 0, 255;
    control_size_inset: "shell-control-size-inset", 0, 1024;
    control_min_size: "shell-control-min-size", 1, 1024;
    control_left_inset: "shell-control-left-inset", 0, 1024;
    control_left_gap: "shell-control-left-gap", 0, 1024;
    control_right_inset: "shell-control-right-inset", 0, 1024;
    control_right_gap: "shell-control-right-gap", 0, 1024;
    control_glyph_min: "shell-control-glyph-min", 1, 1024;
    control_glyph_stroke: "shell-control-glyph-stroke", 1, 1024;
    window_resize_grip: "shell-window-resize-grip", 1, 64;
    window_min_width: "shell-window-min-width", 1, 16384;
    window_min_height: "shell-window-min-height", 1, 16384;
    title_baseline_offset: "shell-title-baseline-offset", 0, 1024;
    title_text_inset: "shell-title-text-inset", 0, 1024;
    border_gradient_top: "shell-border-gradient-top", -255, 255;
    border_gradient_bottom: "shell-border-gradient-bottom", -255, 255;
    title_gradient_top: "shell-title-gradient-top", -255, 255;
    title_gradient_bottom: "shell-title-gradient-bottom", -255, 255;
    panel_gradient_top: "shell-panel-gradient-top", -255, 255;
    panel_gradient_bottom: "shell-panel-gradient-bottom", -255, 255;
    running_width: "shell-running-width", 0, 1024;
    running_height: "shell-running-height", 0, 1024;
    running_radius: "shell-running-radius", 0, 1024;
    icon_padding: "shell-icon-padding", 0, 1024;
    logo_padding: "shell-logo-padding", 0, 1024;
    logo_max_size: "shell-logo-max-size", 0, 1024;
    logo_gap: "shell-logo-gap", 0, 1024;
    logo_raster_size: "shell-logo-raster-size", 1, 1024;
    icon_raster_padding: "shell-icon-raster-padding", 0, 1024;
    icon_raster_min: "shell-icon-raster-min", 1, 1024;
    component_clock_padding: "shell-component-clock-padding", 0, 1024;
    component_label_padding: "shell-component-label-padding", 0, 1024;
    component_monitor_width: "shell-component-monitor-width", 0, 1024;
    component_tray_width: "shell-component-tray-width", 0, 1024;
    component_title_width: "shell-component-title-width", 0, 1024;
    component_text_padding: "shell-component-text-padding", 0, 1024;
    component_baseline_inset: "shell-component-baseline-inset", 0, 1024;
    clock_padding: "shell-clock-padding", 0, 1024;
    clock_tick_size: "shell-clock-tick-size", 0, 1024;
    clock_hour_percent: "shell-clock-hour-percent", 0, 100;
    clock_minute_percent: "shell-clock-minute-percent", 0, 100;
    clock_second_percent: "shell-clock-second-percent", 0, 100;
    placement_origin_x: "shell-placement-origin-x", 0, 1024;
    placement_step: "shell-placement-step", 0, 1024;
    placement_columns: "shell-placement-columns", 1, 1024;
    placement_startup_step: "shell-placement-startup-step", 0, 1024;
    layout_title_h: "shell-layout-title-h", 0, 16384;
    layout_border: "shell-layout-border", 0, 16384;
    layout_panel_h: "shell-layout-panel-h", 0, 16384;
    layout_launcher_w: "shell-layout-launcher-w", 0, 16384;
    layout_menu_w: "shell-layout-menu-w", 0, 16384;
    layout_menu_item_h: "shell-layout-menu-item-h", 0, 16384;
    layout_dock_w: "shell-layout-dock-w", 24, 256;
    layout_dock_padding: "shell-layout-dock-padding", 0, 10;
    layout_dock_gap: "shell-layout-dock-gap", 0, 64;
    layout_dock_margin: "shell-layout-dock-margin", 0, 128;
    layout_dock_tile_alpha: "shell-layout-dock-tile-alpha", 0, 255;
    layout_ws_w: "shell-layout-ws-w", 0, 16384;
    layout_title_font_px: "shell-layout-title-font-px", 6, 64;
    layout_panel_font_px: "shell-layout-panel-font-px", 6, 64;
    effects_corner_radius: "shell-effects-corner-radius", 0, 64;
    effects_shadow: "shell-effects-shadow", 0, 32;
    effects_shadow_alpha: "shell-effects-shadow-alpha", 0, 255;
    effects_blur_radius: "shell-effects-blur-radius", 0, 16;
    effects_blur_iters: "shell-effects-blur-iters", 1, 4;
    effects_panel_alpha: "shell-effects-panel-alpha", 0, 255;
    effects_menu_alpha: "shell-effects-menu-alpha", 0, 255;
    effects_anim_ms: "shell-effects-anim-ms", 0, 2000;
    hover_alpha: "shell-hover-alpha", 0, 255;
    hover_radius: "shell-hover-radius", 0, 1024;
    hover_inset_x: "shell-hover-inset-x", 0, 1024;
    hover_inset_y: "shell-hover-inset-y", 0, 1024;
    menu_text_inset: "shell-menu-text-inset", 0, 1024;
    menu_icon_inset: "shell-menu-icon-inset", 0, 1024;
    menu_icon_padding: "shell-menu-icon-padding", 0, 1024;
    menu_icon_min: "shell-menu-icon-min", 0, 1024;
    menu_icon_max: "shell-menu-icon-max", 0, 1024;
    overlay_gradient_top: "shell-overlay-gradient-top", -255, 255;
    desktop_gradient_top: "shell-desktop-gradient-top", -255, 255;
    desktop_gradient_bottom: "shell-desktop-gradient-bottom", -255, 255;
    switcher_tile: "shell-switcher-tile", 1, 1024;
    switcher_gap: "shell-switcher-gap", 0, 1024;
    switcher_padding: "shell-switcher-padding", 0, 1024;
    switcher_label_height: "shell-switcher-label-height", 1, 1024;
    switcher_radius: "shell-switcher-radius", 0, 1024;
    switcher_shadow: "shell-switcher-shadow", 0, 1024;
    switcher_shadow_alpha: "shell-switcher-shadow-alpha", 0, 255;
    switcher_alpha: "shell-switcher-alpha", 0, 255;
    switcher_highlight_inset: "shell-switcher-highlight-inset", 0, 1024;
    switcher_highlight_radius: "shell-switcher-highlight-radius", 0, 1024;
    switcher_icon_inset: "shell-switcher-icon-inset", 0, 1024;
    switcher_text_inset: "shell-switcher-text-inset", 0, 1024;
    switcher_font_size: "shell-switcher-font-size", 1, 1024;
    switcher_baseline_inset: "shell-switcher-baseline-inset", 0, 1024;
    qs_width: "shell-qs-width", 1, 1024;
    qs_padding: "shell-qs-padding", 0, 1024;
    qs_radius: "shell-qs-radius", 0, 1024;
    qs_shadow: "shell-qs-shadow", 0, 1024;
    qs_shadow_alpha: "shell-qs-shadow-alpha", 0, 255;
    qs_hover_inset: "shell-qs-hover-inset", 0, 1024;
    qs_label_inset: "shell-qs-label-inset", 0, 1024;
    qs_baseline_offset: "shell-qs-baseline-offset", 0, 1024;
    qs_toggle_width: "shell-qs-toggle-width", 1, 1024;
    qs_toggle_height: "shell-qs-toggle-height", 1, 1024;
    qs_toggle_margin: "shell-qs-toggle-margin", 0, 1024;
    qs_knob_inset: "shell-qs-knob-inset", 0, 1024;
    notification_margin: "shell-notification-margin", 0, 1024;
    notification_height: "shell-notification-height", 1, 1024;
    notification_gap: "shell-notification-gap", 0, 1024;
    notification_padding: "shell-notification-padding", 0, 1024;
    notification_min_width: "shell-notification-min-width", 1, 1024;
    notification_slide: "shell-notification-slide", 0, 1024;
    notification_radius: "shell-notification-radius", 0, 1024;
    notification_shadow: "shell-notification-shadow", 0, 1024;
    notification_shadow_alpha: "shell-notification-shadow-alpha", 0, 255;
    notification_accent_inset: "shell-notification-accent-inset", 0, 1024;
    notification_accent_width: "shell-notification-accent-width", 1, 1024;
    notification_accent_radius: "shell-notification-accent-radius", 0, 1024;
    notification_text_inset: "shell-notification-text-inset", 0, 1024;
    notification_baseline_offset: "shell-notification-baseline-offset", 0, 1024;
    widget_width: "shell-widget-width", 1, 1024;
    widget_padding: "shell-widget-padding", 0, 1024;
    widget_clock_gap: "shell-widget-clock-gap", 0, 1024;
    widget_monitor_height: "shell-widget-monitor-height", 1, 1024;
    widget_margin: "shell-widget-margin", 0, 1024;
    widget_gradient_top: "shell-widget-gradient-top", -255, 255;
    widget_gradient_bottom: "shell-widget-gradient-bottom", -255, 255;
    widget_clock_baseline_inset: "shell-widget-clock-baseline-inset", 0, 1024;
    widget_bar_gap: "shell-widget-bar-gap", 0, 1024;
    widget_bar_height: "shell-widget-bar-height", 1, 1024;
    widget_bar_radius: "shell-widget-bar-radius", 0, 1024;
    widget_bar_shade: "shell-widget-bar-shade", -255, 255;
    group_list_width: "shell-group-list-width", 1, 1024;
    group_row_height: "shell-group-row-height", 1, 1024;
    group_padding: "shell-group-padding", 0, 1024;
    group_fan_size: "shell-group-fan-size", 1, 1024;
    group_fan_step_x: "shell-group-fan-step-x", 0, 1024;
    group_fan_step_y: "shell-group-fan-step-y", 0, 1024;
    group_grid_cell: "shell-group-grid-cell", 1, 1024;
    group_columns: "shell-group-columns", 1, 64;
}
impl Visuals {
    /// Global optical material for native shell surfaces with no style rule
    /// (e.g. geometry-owned popup surfaces).
    pub fn glass_material(&self) -> GlassMaterial {
        if self.glass_preset!=GlassPreset::Manual{return GlassMaterial::preset(self.glass_preset);}
        GlassMaterial { refraction: self.glass_refraction, edge_width: self.glass_edge_width,
            highlight: self.glass_highlight, preset: GlassPreset::Manual }
    }
    /// An independent opt-in for compositor titlebar refraction. Legacy
    /// profiles (including both Iris themes) remain pixel-for-pixel opaque.
    pub fn title_glass(&self) -> Option<GlassMaterial> {
        let material = self.glass_material();
        (self.title_glass_alpha < 255 && material.physical()).then_some(material)
    }
    /// Per-surface optical properties inherit from the global shell tokens.
    pub fn glass(&self, style: &crate::Style) -> GlassMaterial {
        self.glass_material().with_style(style)
    }
    fn validate(&self) -> Result<()> {
        if self.control_glyph_stroke > self.control_glyph_min
            || self.control_glyph_min > self.control_min_size
        {
            return Err(invalid("shell-control-glyph-stroke"));
        }

        if self.qs_toggle_width < self.qs_toggle_height
            || self.qs_toggle_height <= 2 * self.qs_knob_inset
        {
            return Err(invalid("shell-qs-knob-inset"));
        }
        if self.qs_width <= 2 * self.qs_padding
            || self.switcher_tile <= 2 * self.switcher_icon_inset
        {
            return Err(invalid("shell-qs-width/shell-switcher-tile"));
        }
        if self.widget_width <= 2 * self.widget_padding
            || self.notification_height <= 2 * self.notification_accent_inset
        {
            return Err(invalid(
                "shell-widget-padding/shell-notification-accent-inset",
            ));
        }
        if self.menu_icon_min > self.menu_icon_max {
            return Err(invalid("shell-menu-icon-min"));
        }
        Ok(())
    }
    /// The same clipped button rectangle is used by painter and pointer routing.
    pub fn control_rect(
        &self,
        content: (i32, i32, i32, i32),
        title_h: i32,
        traffic: bool,
        role: i32,
    ) -> (i32, i32, i32, i32) {
        let (cx, cy, width, _) = content;
        if !(0..3).contains(&role) || title_h <= 0 || width <= 0 {
            return (cx, cy, 0, 0);
        }
        let size = (title_h - self.control_size_inset)
            .max(self.control_min_size)
            .min(title_h)
            .min(width);
        let x = if traffic {
            cx + self.control_left_inset + role * (size + self.control_left_gap)
        } else {
            cx + width
                - (role + 1) * size
                - self.control_right_inset
                - role * self.control_right_gap
        };
        let left = x.clamp(cx, cx + width);
        let right = (x + size).min(cx + width).max(left);
        (
            left,
            cy - title_h + (title_h - size) / 2,
            right - left,
            size,
        )
    }
    pub fn title_rect(&self, content: (i32, i32, i32, i32), title_h: i32, traffic: bool)
        -> (i32, i32, i32, i32)
    {
        let (cx, cy, width, _) = content;
        let mut left = cx + self.title_text_inset.min(width.max(0));
        let mut right = cx + width - self.title_text_inset.min(width.max(0));
        for role in 0..3 {
            let (x, _, w, _) = self.control_rect(content, title_h, traffic, role);
            if traffic { left = left.max(x + w + self.title_text_inset); }
            else { right = right.min(x - self.title_text_inset); }
        }
        (left, cy - title_h, (right - left).max(0), title_h.max(0))
    }
    pub fn cursor_colors(&self) -> [u32; 2] {
        [self.cursor_outline, self.cursor_fill]
    }
    pub fn qs_size(&self, row_height: i32, rows: i32) -> (i32, i32) {
        (self.qs_width, rows * row_height + 2 * self.qs_padding)
    }
    pub fn qs_row(
        &self,
        flyout: (i32, i32, i32, i32),
        row_height: i32,
        index: i32,
    ) -> (i32, i32, i32, i32) {
        (
            flyout.0 + self.qs_padding,
            flyout.1 + self.qs_padding + index * row_height,
            flyout.2 - 2 * self.qs_padding,
            row_height,
        )
    }
}

/// The compositor reads this asset at a configuration boundary. SDK clients
/// validate the same selected path without loading a compositor resource.
pub fn cursor_source(tokens: &Tokens) -> Result<alloc::string::String> {
    let value = tokens
        .get("shell-cursor-source")
        .ok_or_else(|| invalid("shell-cursor-source"))?;
    let path = value
        .as_keyword()
        .ok_or_else(|| invalid("shell-cursor-source"))?;
    if !path.starts_with('/')
        || path.starts_with("//")
        || path.len() > 4096
        || path.chars().any(|c| c.is_control())
        || path
            .split('/')
            .skip(1)
            .any(|p| p.is_empty() || p == "." || p == "..")
    {
        return Err(invalid("shell-cursor-source"));
    }
    Ok(path.into())
}
