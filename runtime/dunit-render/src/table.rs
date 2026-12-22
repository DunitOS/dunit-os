//! Virtual table paint payload: fixed header and clipped visible cells.
use crate::Surface;
use alloc::{string::String, vec::Vec};
use dunit_style::Style;
use dunit_text::Font;
use dunit_ui::Rect;
#[derive(Debug, Clone, PartialEq)]
pub struct TablePaint {
    pub header: Rect,
    pub columns: Vec<String>,
    pub widths: Vec<f32>,
    pub offset: f32,
    pub current_column: usize,
    pub sort: Option<(usize, bool)>,
}
impl TablePaint {
    pub fn header_at(&self, x: f32, y: f32) -> Option<usize> {
        dunit_widgets::table::column_at(self.header, &self.widths, self.offset, x, y)
    }
    pub fn cell_at(&self, viewport: Rect, x: f32, y: f32) -> Option<usize> {
        dunit_widgets::table::column_at(viewport, &self.widths, self.offset, x, y)
    }

    fn column_rects(
        &self,
        viewport: Rect,
        count: usize,
    ) -> impl Iterator<Item = (usize, Rect)> + '_ {
        // The scalar column_rect rejects *every* column if any width is
        // invalid, even a width after the last label/cell being painted.
        let widths = if count != 0
            && self.offset.is_finite()
            && self.offset >= 0.
            && self.widths.iter().all(|w| w.is_finite() && *w > 0.)
        {
            self.widths.as_slice()
        } else {
            &[]
        };
        let offset = self.offset;
        // Use the same signed-zero identity and left-to-right f32 operations
        // as widths[..column].iter().sum::<f32>() in the scalar helper.
        let empty_sum = core::iter::empty::<f32>().sum::<f32>();
        widths
            .iter()
            .take(count)
            .enumerate()
            .scan(empty_sum, move |prefix, (column, &w)| {
                let x = viewport.x + *prefix - offset;
                *prefix += w;
                Some((column, Rect { x, w, ..viewport }))
            })
            .filter(|(_, rect)| rect.x.is_finite())
    }

    pub(crate) fn header(&self, style: &Style, font: &Font, s: &mut Surface) {
        self.paint_header(
            style,
            font,
            s,
            || self.column_rects(self.header, self.columns.len()),
        );
    }

    fn paint_header<R>(
        &self,
        style: &Style,
        font: &Font,
        s: &mut Surface,
        rects: impl FnOnce() -> R,
    )
    where
        R: Iterator<Item = (usize, Rect)>,
    {
        s.with_clip(self.header, |s| {
            if let Some(color) = style.color("table-header-background") {
                s.fill_rect(
                    self.header.x,
                    self.header.y,
                    self.header.w,
                    self.header.h,
                    color,
                );
            }
            // A body-only damage clip must not even validate header widths.
            for (i, rect) in rects() {
                if rect.x >= self.header.x + self.header.w || rect.x + rect.w <= self.header.x {
                    continue;
                }
                let mut label = self.columns[i].clone();
                if let Some((column, ascending)) = self.sort {
                    if column == i {
                        if let Some(mark) = style.keyword(if ascending {
                            "table-sort-asc-mark"
                        } else {
                            "table-sort-desc-mark"
                        }) {
                            label.push(' ');
                            label.push_str(mark);
                        }
                    }
                }
                s.with_clip(rect, |s| {
                    super::paint::paint_text(style, rect, 0., &label, font, s, true)
                });
                if let Some(color) = style.color("border-color") {
                    s.stroke_rect(
                        rect.x,
                        rect.y,
                        rect.w,
                        rect.h,
                        style.number("border-width").unwrap_or(0.),
                        color,
                    );
                }
            }
        });
    }
    pub(crate) fn row(
        &self,
        rect: Rect,
        cells: &[String],
        style: &Style,
        font: &Font,
        s: &mut Surface,
        current: bool,
    ) {
        self.paint_row(
            rect,
            cells,
            style,
            font,
            s,
            current,
            self.column_rects(rect, cells.len()),
        );
    }

    fn paint_row(
        &self,
        rect: Rect,
        cells: &[String],
        style: &Style,
        font: &Font,
        s: &mut Surface,
        current: bool,
        rects: impl Iterator<Item = (usize, Rect)>,
    ) {
        for (i, cell) in rects {
            if cell.x >= rect.x + rect.w || cell.x + cell.w <= rect.x {
                continue;
            }
            s.with_clip(cell, |s| {
                super::paint::paint_text(style, cell, 0., &cells[i], font, s, true)
            });
            if let Some(color) = style.color("border-color") {
                s.stroke_rect(
                    cell.x,
                    cell.y,
                    cell.w,
                    cell.h,
                    style.number("border-width").unwrap_or(0.),
                    color,
                );
            }
            if current && i == self.current_column {
                if let Some(color) = style.color("list-current-color") {
                    s.stroke_rect(
                        cell.x,
                        cell.y,
                        cell.w,
                        cell.h,
                        style.number("border-width").unwrap_or(0.),
                        color,
                    );
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "table_tests.rs"]
mod tests;
