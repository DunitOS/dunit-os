//! Painting a laid-out DUI tree into a [`Surface`].

use dunit_style::value::Color;
use dunit_style::Style;
use dunit_text::Font;
use dunit_ui::layout::Layout;
use dunit_ui::tree::{NodeId, Tree};
use dunit_ui::Rect;

use crate::{surface::Surface, PaintResult, PreparedInput, ScrollArea, TextInput};

/// Resolve visible collection rows at their place in document paint order.
pub type ImageOf<'a> = &'a dyn Fn(NodeId) -> Option<&'a crate::RasterImage>;

pub type ListOf<'a> = &'a dyn Fn(NodeId) -> Option<&'a crate::ListPaint>;

/// Resolve retained input snapshots in document order.
pub type InputOf<'a> = &'a dyn Fn(NodeId) -> Option<&'a TextInput>;
/// Optional immutable geometry for the corresponding input snapshot.
pub type PreparedInputOf<'a> = &'a dyn Fn(NodeId) -> Option<&'a PreparedInput>;

/// Resolve a scroll viewport and scrollbar in document coordinates.
pub type SliderOf<'a> = &'a dyn Fn(NodeId) -> Option<f32>;

pub type ProgressOf<'a> = &'a dyn Fn(NodeId) -> Option<dunit_widgets::progress::ProgressPaint>;

pub type ScrollOf<'a> = &'a dyn Fn(NodeId) -> Option<&'a ScrollArea>;

/// A resolver from a node to its already-cascaded DSS style. Callers build these
/// from [`dunit_style::cascade`]; the painter treats the result as read-only.
pub type StyleOf<'a> = &'a dyn Fn(NodeId) -> Style;

/// Default text/border color when a style declares none: opaque black.
const DEFAULT_INK: Color = Color::rgb(0, 0, 0);
/// Default font size, matching the widget measurer.
const DEFAULT_FONT_PX: f32 = 14.0;

/// Paint the whole tree into `surface`, in document order (parents before
/// children, so children paint on top). Each node contributes its background
/// fill, border stroke and text, as declared by its resolved [`Style`].
pub fn paint(
    tree: &Tree,
    layout: &Layout,
    style_of: StyleOf,
    font: &Font,
    surface: &mut Surface,
) -> PaintResult {
    if tree.is_empty() {
        return Ok(());
    }
    paint_node(
        tree,
        layout,
        tree.root(),
        style_of,
        font,
        surface,
        false,
        &|_| None,
        &|_| None,
        &|_| None,
        &|_| None,
        &|_| None,
        &|_| None,
        &|_| None,
    )
}

/// Paint within `clip`, additionally containing each node and its descendants
/// in its layout box, with its shadow clipped by its parent. Retained
/// renderers invalidate visual bounds including shadows: glyph
/// overhang and oversized children cannot paint outside the recorded bounds.
pub fn paint_clipped(
    tree: &Tree,
    layout: &Layout,
    style_of: StyleOf,
    font: &Font,
    surface: &mut Surface,
    clip: Rect,
) -> PaintResult {
    paint_clipped_with_inputs(tree, layout, style_of, font, surface, clip, &|_| None)
}

/// Paint retained input snapshots in document order, respecting ancestor clips.
pub fn paint_clipped_with_inputs(
    tree: &Tree,
    layout: &Layout,
    style_of: StyleOf,
    font: &Font,
    surface: &mut Surface,
    clip: Rect,
    input_of: InputOf<'_>,
) -> PaintResult {
    paint_clipped_with_widgets(
        tree,
        layout,
        style_of,
        font,
        surface,
        clip,
        input_of,
        &|_| None,
    )
}

/// Paint retained input and scroll snapshots in document order.
pub fn paint_clipped_with_widgets(
    tree: &Tree,
    layout: &Layout,
    style_of: StyleOf,
    font: &Font,
    surface: &mut Surface,
    clip: Rect,
    input_of: InputOf<'_>,
    scroll_of: ScrollOf<'_>,
) -> PaintResult {
    paint_clipped_with_sliders(
        tree,
        layout,
        style_of,
        font,
        surface,
        clip,
        input_of,
        scroll_of,
        &|_| None,
    )
}

pub fn paint_clipped_with_sliders(
    tree: &Tree,
    layout: &Layout,
    style_of: StyleOf,
    font: &Font,
    surface: &mut Surface,
    clip: Rect,
    input_of: InputOf<'_>,
    scroll_of: ScrollOf<'_>,
    slider_of: SliderOf<'_>,
) -> PaintResult {
    paint_clipped_with_progress(
        tree,
        layout,
        style_of,
        font,
        surface,
        clip,
        input_of,
        scroll_of,
        slider_of,
        &|_| None,
    )
}

pub fn paint_clipped_with_progress(
    tree: &Tree,
    layout: &Layout,
    style_of: StyleOf,
    font: &Font,
    surface: &mut Surface,
    clip: Rect,
    input_of: InputOf<'_>,
    scroll_of: ScrollOf<'_>,
    slider_of: SliderOf<'_>,
    progress_of: ProgressOf<'_>,
) -> PaintResult {
    paint_clipped_with_lists(
        tree,
        layout,
        style_of,
        font,
        surface,
        clip,
        input_of,
        scroll_of,
        slider_of,
        progress_of,
        &|_| None,
    )
}
pub fn paint_clipped_with_lists(
    tree: &Tree,
    layout: &Layout,
    style_of: StyleOf,
    font: &Font,
    surface: &mut Surface,
    clip: Rect,
    input_of: InputOf<'_>,
    scroll_of: ScrollOf<'_>,
    slider_of: SliderOf<'_>,
    progress_of: ProgressOf<'_>,
    list_of: ListOf<'_>,
) -> PaintResult {
    paint_clipped_with_prepared_inputs(
        tree,
        layout,
        style_of,
        font,
        surface,
        clip,
        input_of,
        scroll_of,
        slider_of,
        progress_of,
        list_of,
        &|_| None,
    )
}
/// The generic painter can share an input's prepared geometry with layout/hit
/// consumers. Omitted geometry follows the standalone compatibility path.
pub fn paint_clipped_with_prepared_inputs(
    tree: &Tree,
    layout: &Layout,
    style_of: StyleOf,
    font: &Font,
    surface: &mut Surface,
    clip: Rect,
    input_of: InputOf<'_>,
    scroll_of: ScrollOf<'_>,
    slider_of: SliderOf<'_>,
    progress_of: ProgressOf<'_>,
    list_of: ListOf<'_>,
    prepared_of: PreparedInputOf<'_>,
) -> PaintResult {
    paint_clipped_with_images(tree, layout, style_of, font, surface, clip, input_of,
        scroll_of, slider_of, progress_of, list_of, prepared_of, &|_| None)
}

/// Retained images use the same paint order, clipping, and damage as widgets.
pub fn paint_clipped_with_images(
    tree: &Tree,
    layout: &Layout,
    style_of: StyleOf,
    font: &Font,
    surface: &mut Surface,
    clip: Rect,
    input_of: InputOf<'_>,
    scroll_of: ScrollOf<'_>,
    slider_of: SliderOf<'_>,
    progress_of: ProgressOf<'_>,
    list_of: ListOf<'_>,
    prepared_of: PreparedInputOf<'_>,
    image_of: ImageOf<'_>,
) -> PaintResult {
    let mut result = Ok(());
    if !tree.is_empty() {
        surface.with_clip(clip, |s| {
            result = paint_node(
                tree,
                layout,
                tree.root(),
                style_of,
                font,
                s,
                true,
                input_of,
                scroll_of,
                slider_of,
                progress_of,
                list_of,
                prepared_of,
                image_of,
            );
        });
    }
    result
}

fn paint_node(
    tree: &Tree,
    layout: &Layout,
    id: NodeId,
    style_of: StyleOf,
    font: &Font,
    surface: &mut Surface,
    contained: bool,
    input_of: InputOf<'_>,
    scroll_of: ScrollOf<'_>,
    slider_of: SliderOf<'_>,
    progress_of: ProgressOf<'_>,
    list_of: ListOf<'_>,
    prepared_of: PreparedInputOf<'_>,
    image_of: ImageOf<'_>,
) -> PaintResult {
    let rect = layout.rect(id);
    let style = style_of(id);
    let glass=dunit_style::shell::GlassMaterial::from_style(&style);
    let radius=style.number("radius").unwrap_or(glass.radius(0) as f32);
    if let Some(shadow) = style
        .get("shadow")
        .and_then(dunit_style::effects::Shadow::parse)
    {
        surface.drop_shadow(rect, radius, shadow);
    }
    let rounded = style.keyword("clip") == Some("rounded");
    let draw = |s: &mut Surface| {
        if rounded {
            s.with_rounded_clip(rect, radius, |s| {
                paint_contents(
                    tree,
                    layout,
                    id,
                    &style,
                    style_of,
                    font,
                    s,
                    contained,
                    true,
                    input_of,
                    scroll_of,
                    slider_of,
                    progress_of,
                    list_of,
                    prepared_of,
                    image_of,
                )
            })
        } else {
            paint_contents(
                tree,
                layout,
                id,
                &style,
                style_of,
                font,
                s,
                contained,
                false,
                input_of,
                scroll_of,
                slider_of,
                progress_of,
                list_of,
                prepared_of,
                image_of,
            )
        }
    };
    if contained || style.keyword("clip") == Some("rect") {
        let mut result = Ok(());
        surface.with_clip(rect, |s| {
            result = draw(s);
        });
        result
    } else {
        draw(surface)
    }
}

fn paint_contents(
    tree: &Tree,
    layout: &Layout,
    id: NodeId,
    style: &Style,
    style_of: StyleOf,
    font: &Font,
    surface: &mut Surface,
    contained: bool,
    group: bool,
    input_of: InputOf<'_>,
    scroll_of: ScrollOf<'_>,
    slider_of: SliderOf<'_>,
    progress_of: ProgressOf<'_>,
    list_of: ListOf<'_>,
    prepared_of: PreparedInputOf<'_>,
    image_of: ImageOf<'_>,
) -> PaintResult {
    // Keep heavyweight widget/effect/text scratch allocations out of every
    // recursive ancestor frame. Native clients have a fixed-size stack:
    // own-node paint must finish before the child traversal enters another
    // node or scroll/rounded clip scope.
    paint_own(tree, layout, id, style, font, surface, group, input_of,
        slider_of, progress_of, list_of, prepared_of, image_of)?;
    let tag = tree.node(id).kind.tag();
    let scroll = matches!(tag, "Scroll" | "Textarea" | "List" | "Tree" | "Table")
        .then(|| scroll_of(id))
        .flatten();
    let children = |surface: &mut Surface| -> PaintResult {
        for &c in &tree.node(id).children {
            paint_node(
                tree,
                layout,
                c,
                style_of,
                font,
                surface,
                contained,
                input_of,
                scroll_of,
                slider_of,
                progress_of,
                list_of,
                prepared_of,
                image_of,
            )?;
        }
        Ok(())
    };
    if let Some(scroll) = scroll {
        let mut result = Ok(());
        surface.with_clip(scroll.viewport, |surface| result = children(surface));
        result?;
        crate::scroll::paint(scroll, style, surface);
    } else {
        children(surface)?;
    }
    Ok(())
}

/// Nonrecursive own-node phase. The noinline boundary is intentional:
/// retain normal leaf rendering scratch once, not once per ancestor.
#[inline(never)]
fn paint_own(
    tree: &Tree,
    layout: &Layout,
    id: NodeId,
    style: &Style,
    font: &Font,
    surface: &mut Surface,
    group: bool,
    input_of: InputOf<'_>,
    slider_of: SliderOf<'_>,
    progress_of: ProgressOf<'_>,
    list_of: ListOf<'_>,
    prepared_of: PreparedInputOf<'_>,
    image_of: ImageOf<'_>,
) -> PaintResult {
    let rect = layout.rect(id);
    let glass=dunit_style::shell::GlassMaterial::from_style(style);
    let radius=style.number("radius").unwrap_or(glass.radius(0) as f32);
    if glass.physical(){
        let blur=style.number("backdrop-blur").unwrap_or(glass.blur_radius(0) as f32);
        surface.liquid_glass(rect,radius,glass,blur.clamp(0.,32.) as i32,
            style.color("color").unwrap_or(DEFAULT_INK),style.color("background"));
    }else{
        surface.backdrop_blur(rect,style.number("backdrop-blur").unwrap_or(0.),if group{0.}else{radius})?;
    }

    let border = style.number("border-width").unwrap_or(0.0);
    let background=if glass.physical(){None}else{style.color("background")};
    let gradient = if glass.physical(){None}else{style
        .get("background-gradient")
        .and_then(dunit_style::effects::Gradient::parse)};
    if group || radius > 0. || gradient.is_some() {
        surface.paint_box(
            rect,
            radius,
            background,
            gradient,
            border,
            style.color("border-color").unwrap_or(DEFAULT_INK),
            group,
        );
    } else {
        if let Some(bg) = background {
            surface.fill_rect(rect.x, rect.y, rect.w, rect.h, bg);
        }
        if border > 0. {
            surface.stroke_rect(
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                border,
                style.color("border-color").unwrap_or(DEFAULT_INK),
            );
        }
    }

    let tag = tree.node(id).kind.tag();
    if tag == "Image" {
        if let Some(image) = image_of(id) {
            let x = rect.x + (rect.w - image.width() as f32) * 0.5;
            let y = rect.y + (rect.h - image.height() as f32) * 0.5;
            surface.with_clip(rect, |s| s.blit_image(
                (if x < 0. { x - 0.5 } else { x + 0.5 }) as i32, (if y < 0. { y - 0.5 } else { y + 0.5 }) as i32, image.rgba(),
                image.width() as usize, image.height() as usize,
            ));
        }
    } else if let Some(list) = list_of(id) {
        list.paint(style, font, surface);
    } else if let Some(progress) = matches!(tag, "Progress" | "Busy")
        .then(|| progress_of(id))
        .flatten()
    {
        crate::progress::paint(rect, style, progress, surface);
    } else if let Some(fraction) = matches!(tag, "Slider" | "VerticalSlider")
        .then(|| slider_of(id))
        .flatten()
    {
        crate::slider::paint(
            rect,
            style,
            fraction,
            dunit_widgets::slider::SliderOrientation::from_tag(tag),
            surface,
        );
    } else if let Some(input) = matches!(tag, "Input" | "Textarea" | "Spinbox")
        .then(|| input_of(id))
        .flatten()
    {
        if let Some(prepared) = prepared_of(id) {
            input.paint_prepared(font, style, rect, surface, prepared);
        } else {
            input.paint(font, style, rect, surface);
        }
    } else if dunit_style::indicator::Indicator::supports(tag) {
        let [top, right, bottom, left] = style.padding().unwrap_or([0.; 4]);
        let content = Rect {
            x: rect.x + border + left,
            y: rect.y + border + top,
            w: (rect.w - 2. * border - left - right).max(0.),
            h: (rect.h - 2. * border - top - bottom).max(0.),
        };
        surface.with_clip(rect, |surface| {
            crate::indicator::paint(tag, style, content, font, surface);
            if let Some(text) = node_text(tree, id) {
                let offset =
                    dunit_style::indicator::Indicator::from_style(style).label_offset(true);
                let label = Rect {
                    x: rect.x + offset,
                    w: (rect.w - offset).max(0.),
                    ..rect
                };
                paint_text(style, label, border, text, font, surface, true);
            }
        });
    } else if let Some(text) = node_text(tree, id) {
        paint_text(
            style,
            rect,
            border,
            text,
            font,
            surface,
            matches!(tag, "Button" | "ToggleButton"),
        );
    }

    Ok(())
}

/// The non-empty text of a node, if any.
fn node_text(tree: &Tree, id: NodeId) -> Option<&str> {
    match tree.node(id).text.as_deref() {
        Some(t) if !t.is_empty() => Some(t),
        _ => None,
    }
}

/// Draw a single line of text inside `rect`'s content box (inset by border and
/// padding), on the font baseline.
pub(crate) fn paint_text(
    style: &Style,
    rect: Rect,
    border: f32,
    text: &str,
    font: &Font,
    surface: &mut Surface,
    center: bool,
) {
    let px = style.number("font-size").unwrap_or(DEFAULT_FONT_PX);
    let ink = style.color("color").unwrap_or(DEFAULT_INK);
    let [pad_t, _, pad_b, pad_l] = style.padding().unwrap_or([0.0; 4]);
    let origin_x = rect.x + border + pad_l;
    let metrics = font.line_metrics(px);
    let offset_y = if center {
        let content_height = (rect.h - 2. * border - pad_t - pad_b).max(0.);
        (content_height - metrics.line_height()).max(0.) / 2.
    } else {
        0.
    };
    let baseline = round_i32(rect.y + border + pad_t + offset_y + metrics.ascent);
    let (left, _, right, _) = surface.clip_bounds();
    let cropped = left > round_i32(rect.x) as usize || right < round_i32(rect.x + rect.w) as usize;
    let mut draw_glyph = |glyph, x| {
        if let Some(bitmap) = surface.rasterize(font, glyph, px) {
            surface.blit_glyph(&bitmap, x + bitmap.left, baseline - bitmap.top, ink);
        }
    };
    if !cropped || !px.is_finite() || px <= 0. || !origin_x.is_finite() {
        for g in font.layout_line(text, px).0 {
            draw_glyph(g.glyph, round_i32(origin_x + g.x));
        }
        return;
    }

    let (ink_left, ink_right) = font.horizontal_bounds_px(px);
    let scale = font.scale_for_px(px);
    let mut pen = 0.;
    for ch in text.chars() {
        let x = round_i32(origin_x + pen);
        // Unkerned advances are nonnegative. Allow for outline overhang
        // and the rasterizer's pixel padding before skipping ink.
        if x as f32 + ink_left - 2. >= right as f32 {
            break;
        }
        let glyph = font.glyph_index(ch);
        if x as f32 + ink_right + 2. >= left as f32 {
            draw_glyph(glyph, x);
        }
        pen += font.glyph_metrics(glyph).advance as f32 * scale;
    }
}

fn round_i32(v: f32) -> i32 {
    if v <= 0.0 {
        0
    } else {
        (v + 0.5) as i32
    }
}
