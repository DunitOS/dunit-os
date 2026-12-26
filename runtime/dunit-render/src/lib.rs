//! CPU painter for the DUI/DSS UI Runtime.
//!
//! [`Surface`] is an ARGB8888 pixel buffer (`0xAARRGGBB` per pixel, the format
//! the gui-v1 compositor blits) with clipped, alpha-blended [`Surface::fill_rect`]
//! and [`Surface::stroke_rect`] primitives and glyph-coverage blitting. [`paint`]
//! walks a laid-out [`dunit_ui`] tree and, using a caller-supplied per-node DSS
//! [`dunit_style::Style`] resolver and a [`dunit_text::Font`], draws each node's
//! rounded background, gradient, shadow, border and text into the surface.
//!
//! The painter is pure mechanism: it does not resolve the cascade or lay out the
//! tree itself (callers pass the results in), which keeps it decoupled from the
//! widget/theme policy above it and trivially host-testable — paint into a
//! `Vec<u32>` and assert on pixels.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod blur;
pub mod liquid_glass;
mod clip;
mod effects;
mod font_catalog;
mod indicator;
mod paint;
mod prepared_input;
mod progress;
pub mod raster;
mod scroll;
mod slider;
mod surface;
mod text_input;
pub use prepared_input::PreparedInput;

pub use effects::visual_bounds;

/// Immutable, bounded straight-alpha RGBA image for a retained image leaf.
/// Dimensions describe actual pixels, not a resampling request. Construct
/// once and share through Arc when rebuilding an application's view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RasterImage {
    width: u32,
    height: u32,
    rgba: alloc::vec::Vec<u8>,
}
impl RasterImage {
    pub fn new(width: u32, height: u32, rgba: alloc::vec::Vec<u8>) -> Option<Self> {
        if width == 0 || height == 0 || width > 1024 || height > 1024
            || (width as usize).checked_mul(height as usize)?.checked_mul(4)? != rgba.len()
        {
            return None;
        }
        Some(Self { width, height, rgba })
    }
    pub fn width(&self) -> u32 { self.width }
    pub fn height(&self) -> u32 { self.height }
    pub fn rgba(&self) -> &[u8] { &self.rgba }
}
pub use font_catalog::{CatalogLine, CatalogLines, FontCatalog, MAX_FONT_CATALOG_FACES};
pub use paint::{
    paint, paint_clipped, paint_clipped_with_inputs, paint_clipped_with_progress,
    paint_clipped_with_sliders, paint_clipped_with_widgets, InputOf, ProgressOf, ScrollOf,
    SliderOf, StyleOf,
};
pub use scroll::ScrollArea;
pub use surface::{pack_argb, Surface};
pub use text_input::{input_content_rect, SpinboxPaint, TextInput};

/// Effect scratch allocation failure. A caller must discard a partially painted frame.
pub type PaintResult = core::result::Result<(), alloc::collections::TryReserveError>;

mod list;
pub use list::{ListPaint, ListRowPaint, TreeRowPaint};
pub use paint::{paint_clipped_with_lists, paint_clipped_with_prepared_inputs, paint_clipped_with_images, PreparedInputOf, ImageOf};
mod table;
pub use table::TablePaint;

mod visual_lines;
pub use visual_lines::{CaretAffinity, TextPosition, VisualLine, VisualLines};
