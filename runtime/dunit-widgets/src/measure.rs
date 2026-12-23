//! Intrinsic content sizing for widgets.
//!
//! Layout ([`dunit_ui::layout_measured`]) asks for the content size of each
//! element leaf; [`intrinsic_size`] answers using the widget kind, its text and
//! its resolved DSS [`Style`] (font size, padding, border). Text metrics come
//! from a [`TextMeasure`] source so the sizing logic stays decoupled from font
//! loading; [`FontMeasure`] adapts a [`dunit_text::Font`].

use dunit_style::Style;
use dunit_text::Font;

use crate::kind::Widget;

/// Default minimum track length for sliders/progress/inputs, in pixels.
const MIN_TRACK: f32 = 120.0;
/// Default font size when a style sets none, in pixels.
const DEFAULT_FONT_PX: f32 = 14.0;

/// A source of single-line text measurements in pixels.
pub trait TextMeasure {
    /// The `(width, height)` of `text` rendered on one line at `font_size` px.
    fn measure(&self, text: &str, font_size: f32) -> (f32, f32);
}

/// A [`TextMeasure`] backed by a real [`dunit_text::Font`].
pub struct FontMeasure<'a> {
    pub font: &'a Font,
}

impl TextMeasure for FontMeasure<'_> {
    fn measure(&self, text: &str, font_size: f32) -> (f32, f32) {
        // Intrinsic sizing needs advances, not the positioned glyph vector.
        // Accumulate in the same f32 order as Font::layout_line, including
        // the .notdef advance for scalars absent from this face.
        let scale = self.font.scale_for_px(font_size);
        let mut width = 0.0f32;
        for ch in text.chars() {
            let glyph = self.font.glyph_index(ch);
            width += self.font.glyph_metrics(glyph).advance as f32 * scale;
        }
        let height = self.font.line_metrics(font_size).line_height();
        (width, height)
    }
}

/// Intrinsic content size of a widget: its text (if any) plus the padding and
/// border declared in `style`. Returns the box layout should reserve for the
/// widget's own content, before any DUI-attribute padding is folded in.
pub fn intrinsic_size(
    widget: Widget,
    text: Option<&str>,
    style: &Style,
    measure: &dyn TextMeasure,
) -> (f32, f32) {
    let font = style.number("font-size").unwrap_or(DEFAULT_FONT_PX);
    let (pad_h, pad_v) = pad_edges(style);
    let border = style.number("border-width").unwrap_or(0.0);
    let frame_w = pad_h + 2.0 * border;
    let frame_h = pad_v + 2.0 * border;

    let (cw, ch) = match widget {
        Widget::Text => text_size(text, font, measure),
        Widget::Button | Widget::ToggleButton | Widget::Notification => {
            text_size(text, font, measure)
        }
        Widget::Checkbox | Widget::Radio | Widget::Switch => {
            let (tw, th) = text_size(text, font, measure);
            let indicator = dunit_style::indicator::Indicator::from_style(style);
            (
                indicator.label_offset(text.is_some_and(|t| !t.is_empty())) + tw,
                fmax(indicator.height, th),
            )
        }
        Widget::Icon => {
            let s = style.number("icon-size").unwrap_or(font);
            (s, s)
        }
        Widget::Input => {
            // Fit the placeholder/content but never below the minimum track.
            let (tw, th) = text_size(text, font, measure);
            (
                fmax(tw, MIN_TRACK) + style.number("spinbox-button-width").unwrap_or(0.).max(0.),
                th,
            )
        }
        // Preserve generic DUI's unthemed intrinsic defaults. SDK profiles
        // supply their own geometry; no label is painted inside a typed slider.
        Widget::Slider | Widget::VerticalSlider => {
            let length = style.number("slider-min-track").unwrap_or(MIN_TRACK);
            let breadth = fmax(
                style
                    .number("slider-thumb-size")
                    .unwrap_or(fmax(font, 16.0)),
                style.number("slider-track-height").unwrap_or(0.),
            );
            if widget == Widget::VerticalSlider {
                (breadth, length)
            } else {
                (length, breadth)
            }
        }
        Widget::Progress => (
            style.number("progress-min-track").unwrap_or(MIN_TRACK),
            style
                .number("progress-thickness")
                .or_else(|| style.number("thickness"))
                .unwrap_or(6.0),
        ),
        Widget::List | Widget::Menu => {
            // Generic DUI collections may supply children. Without explicit
            // sizing, collection leaves reserve one line at minimum width.
            let line = measure.measure("W", font).1;
            (MIN_TRACK, line)
        }
    };
    (cw + frame_w, ch + frame_h)
}

/// Text box for an optional string; empty/absent text still reserves one line's
/// height so an empty label or button keeps its vertical rhythm.
fn text_size(text: Option<&str>, font: f32, measure: &dyn TextMeasure) -> (f32, f32) {
    match text {
        Some(t) if !t.is_empty() => measure.measure(t, font),
        _ => (0.0, measure.measure("", font).1),
    }
}

/// Horizontal (`left+right`) and vertical (`top+bottom`) padding from the
/// `padding` style property, following CSS 1/2/4-value shorthand.
fn pad_edges(style: &Style) -> (f32, f32) {
    let [top, right, bottom, left] = style.padding().unwrap_or([0.0; 4]);
    (left + right, top + bottom)
}

#[inline]
fn fmax(a: f32, b: f32) -> f32 {
    if a > b {
        a
    } else {
        b
    }
}
