//! The layout engine: a constraint/flex pass over a [`Tree`] that assigns a
//! pixel [`Rect`] to every node. Two passes — a bottom-up *measure* that resolves
//! each node's desired size, then a top-down *arrange* that distributes space and
//! places children per container kind.
//!
//! Containers: `Row`/`Column` are flex lines (main-axis distribution with `grow`,
//! cross-axis alignment), `Stack` overlaps children, `Grid` is a fixed-column
//! table, and `Scroll` stacks content vertically at natural height (content may
//! exceed the viewport). Non-container elements are sized leaves.

use alloc::vec;
use alloc::vec::Vec;

use crate::attrs::{Align, Attrs, Sizing};
use crate::tree::{Kind, NodeId, Tree};

/// An axis-aligned rectangle in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The computed layout: one rect per node, indexed by [`NodeId`].
#[derive(Debug, Clone)]
pub struct Layout {
    boxes: Vec<Rect>,
}

impl Layout {
    /// The rect assigned to `id`.
    pub fn rect(&self, id: NodeId) -> Rect {
        self.boxes[id.0 as usize]
    }

    /// Re-measure and arrange an existing subtree at an explicit rectangle.
    /// Compound controls use this after assigning pane geometry. Invalid input
    /// leaves the layout untouched.
    pub fn relayout_subtree(&mut self,tree:&Tree,id:NodeId,rect:Rect,measure_fn:Measurer)->bool {
        if self.boxes.len()!=tree.len()||id.0 as usize>=tree.len()||![rect.x,rect.y,rect.w,rect.h].iter().all(|v|v.is_finite())||rect.w<0.||rect.h<0. {return false;}
        let mut desired=vec![(0.,0.);tree.len()];measure(tree,id,rect.w,rect.h,&mut desired,measure_fn);
        let mut boxes=self.boxes.clone();arrange(tree,id,rect,&desired,&mut boxes);
        if boxes.iter().any(|r|![r.x,r.y,r.w,r.h].iter().all(|v|v.is_finite())||r.w<0.||r.h<0.){return false;}self.boxes=boxes;true
    }
    /// Translate a node and its descendants atomically. Invalid node IDs,
    /// tree/layout sizes, offsets or overflow leave the layout unchanged.
    pub fn translate_subtree(&mut self, tree: &Tree, id: NodeId, dx: f32, dy: f32) -> bool {
        fn valid(layout: &Layout, tree: &Tree, id: NodeId, dx: f32, dy: f32) -> bool {
            let rect = layout.rect(id);
            (rect.x + dx).is_finite() && (rect.y + dy).is_finite()
                && tree.node(id).children.iter().all(|&child| valid(layout, tree, child, dx, dy))
        }
        fn apply(layout: &mut Layout, tree: &Tree, id: NodeId, dx: f32, dy: f32) {
            let rect = &mut layout.boxes[id.0 as usize];
            rect.x += dx;
            rect.y += dy;
            for &child in &tree.node(id).children { apply(layout, tree, child, dx, dy); }
        }
        if self.boxes.len() != tree.len() || id.0 as usize >= tree.len()
            || !dx.is_finite() || !dy.is_finite() || !valid(self, tree, id, dx, dy) { return false; }
        apply(self, tree, id, dx, dy);
        true
    }
}

/// A content measurer: given a node, return the intrinsic `(width, height)` of
/// its own content (used for non-container [`Kind::Element`] leaves — e.g. a
/// widget sizing to its text). Containers derive their size from children and
/// ignore this. The default [`layout`] uses a zero measurer.
pub type Measurer<'a> = &'a dyn Fn(NodeId) -> (f32, f32);

/// Lay out `tree` into a `avail_w * avail_h` viewport. The root fills the
/// viewport; every descendant is placed relative to it. Element leaves get zero
/// content size — use [`layout_measured`] to size them to real content.
pub fn layout(tree: &Tree, avail_w: f32, avail_h: f32) -> Layout {
    layout_measured(tree, avail_w, avail_h, &|_| (0.0, 0.0))
}

/// Measure a subtree without arranging its siblings.
pub fn measure_subtree(tree:&Tree,id:NodeId,avail_w:f32,avail_h:f32,measure_fn:Measurer)->Option<(f32,f32)> {
    if id.0 as usize>=tree.len()||!avail_w.is_finite()||!avail_h.is_finite()||avail_w<0.||avail_h<0. {return None;}
    let mut desired=vec![(0.,0.);tree.len()];let (w,h)=measure(tree,id,avail_w,avail_h,&mut desired,measure_fn);
    (w.is_finite()&&h.is_finite()&&w>=0.&&h>=0.).then_some((w,h))
}

/// Like [`layout`], but `measure` supplies the intrinsic content size of each
/// non-container element leaf (widget text, icon glyph, ...).
pub fn layout_measured(tree: &Tree, avail_w: f32, avail_h: f32, measure_fn: Measurer) -> Layout {
    let n = tree.len();
    let mut desired = vec![(0.0f32, 0.0f32); n];
    if n == 0 {
        return Layout { boxes: Vec::new() };
    }
    measure(tree, tree.root(), avail_w, avail_h, &mut desired, measure_fn);

    let mut boxes = vec![Rect::default(); n];
    let root_rect = Rect { x: 0.0, y: 0.0, w: avail_w, h: avail_h };
    arrange(tree, tree.root(), root_rect, &desired, &mut boxes);
    Layout { boxes }
}

// ---- measure ------------------------------------------------------------

fn measure(
    tree: &Tree,
    id: NodeId,
    avail_w: f32,
    avail_h: f32,
    desired: &mut Vec<(f32, f32)>,
    mfn: Measurer,
) -> (f32, f32) {
    let node = tree.node(id);
    let a = &node.attrs;
    let inner_w = fmax(avail_w - a.padding.horizontal(), 0.0);
    let inner_h = fmax(avail_h - a.padding.vertical(), 0.0);

    let (content_w, content_h) = match &node.kind {
        Kind::Row => measure_line(tree, node.children.as_slice(), a, inner_w, inner_h, true, desired, mfn),
        Kind::Column => measure_line(tree, node.children.as_slice(), a, inner_w, inner_h, false, desired, mfn),
        Kind::Scroll => measure_line(tree, node.children.as_slice(), a, inner_w, inner_h, false, desired, mfn),
        Kind::Stack => {
            let mut w = 0.0f32;
            let mut h = 0.0f32;
            for &c in &node.children {
                let (cw, ch) = measure(tree, c, inner_w, inner_h, desired, mfn);
                w = fmax(w, cw);
                h = fmax(h, ch);
            }
            (w, h)
        }
        Kind::Grid => measure_grid(tree, node.children.as_slice(), a, inner_w, inner_h, desired, mfn),
        Kind::Element(_) => mfn(id),
    };

    // Fold padding back in, then let explicit sizing override the content size.
    let outer_w = content_w + a.padding.horizontal();
    let outer_h = content_h + a.padding.vertical();
    let w = clamp_opt(resolve(a.width, avail_w, outer_w), a.min_w, a.max_w);
    let measured_h = if node.kind == Kind::Scroll {
        match a.height {
            Sizing::Grow(_) => a.padding.vertical(),
            Sizing::Auto => outer_h.min(avail_h),
            _ => outer_h,
        }
    } else { outer_h };
    let h = clamp_opt(resolve(a.height, avail_h, measured_h), a.min_h, a.max_h);
    desired[id.0 as usize] = (w, h);
    (w, h)
}

/// Measure a Row (`horizontal`) or Column line: main = sum + gaps, cross = max.
fn measure_line(
    tree: &Tree,
    children: &[NodeId],
    a: &Attrs,
    inner_w: f32,
    inner_h: f32,
    horizontal: bool,
    desired: &mut Vec<(f32, f32)>,
    mfn: Measurer,
) -> (f32, f32) {
    let mut main = 0.0f32;
    let mut cross = 0.0f32;
    for &c in children {
        let (cw, ch) = measure(tree, c, inner_w, inner_h, desired, mfn);
        let (cmain, ccross) = if horizontal { (cw, ch) } else { (ch, cw) };
        main += cmain;
        cross = fmax(cross, ccross);
    }
    if children.len() > 1 {
        main += a.spacing * (children.len() as f32 - 1.0);
    }
    if horizontal {
        (main, cross)
    } else {
        (cross, main)
    }
}

fn measure_grid(
    tree: &Tree,
    children: &[NodeId],
    a: &Attrs,
    inner_w: f32,
    inner_h: f32,
    desired: &mut Vec<(f32, f32)>,
    mfn: Measurer,
) -> (f32, f32) {
    let cols = a.columns.max(1) as usize;
    let cell_avail_w = (inner_w - a.spacing * (cols as f32 - 1.0)) / cols as f32;
    let mut col_w = 0.0f32;
    let rows = children.len().div_ceil(cols);
    let mut row_h = vec![0.0f32; rows];
    for (i, &c) in children.iter().enumerate() {
        let (cw, ch) = measure(tree, c, fmax(cell_avail_w, 0.0), inner_h, desired, mfn);
        col_w = fmax(col_w, cw);
        let r = i / cols;
        row_h[r] = fmax(row_h[r], ch);
    }
    let total_w = col_w * cols as f32 + a.spacing * (cols as f32 - 1.0);
    let mut total_h = 0.0f32;
    for (r, &h) in row_h.iter().enumerate() {
        total_h += h;
        if r > 0 {
            total_h += a.spacing;
        }
    }
    (total_w, total_h)
}

// ---- arrange ------------------------------------------------------------

fn arrange(tree: &Tree, id: NodeId, rect: Rect, desired: &[(f32, f32)], boxes: &mut Vec<Rect>) {
    boxes[id.0 as usize] = rect;
    let node = tree.node(id);
    let a = &node.attrs;
    let inner = Rect {
        x: rect.x + a.padding.left,
        y: rect.y + a.padding.top,
        w: fmax(rect.w - a.padding.horizontal(), 0.0),
        h: fmax(rect.h - a.padding.vertical(), 0.0),
    };
    match &node.kind {
        Kind::Row => arrange_line(tree, &node.children, a, inner, true, desired, boxes),
        Kind::Column => arrange_line(tree, &node.children, a, inner, false, desired, boxes),
        Kind::Stack => {
            for &c in &node.children {
                let ca = &tree.node(c).attrs;
                let w = clamp_opt(resolve_fill(ca.width, inner.w), ca.min_w, ca.max_w);
                let h = clamp_opt(resolve_fill(ca.height, inner.h), ca.min_h, ca.max_h);
                let child = Rect {
                    x: inner.x + cross_offset(a.main_align, inner.w, w),
                    y: inner.y + cross_offset(a.cross_align, inner.h, h),
                    w,
                    h,
                };
                arrange(tree, c, child, desired, boxes);
            }
        }
        Kind::Scroll => {
            // Stack natural content; viewport clipping/offset belong to the
            // retained scroll controller, not to layout measurement.
            let mut y = inner.y;
            for &c in &node.children {
                let ca = &tree.node(c).attrs;
                let (dw, dh) = desired[c.0 as usize];
                let width = match ca.width {
                    Sizing::Auto | Sizing::Grow(_) => fmax(inner.w, dw),
                    _ => resolve_fill(ca.width, inner.w),
                };
                let w = clamp_opt(width, ca.min_w, ca.max_w);
                let child = Rect { x: inner.x, y, w, h: dh };
                arrange(tree, c, child, desired, boxes);
                y += dh + a.spacing;
            }
        }
        Kind::Grid => arrange_grid(tree, &node.children, a, inner, desired, boxes),
        Kind::Element(_) => {}
    }
}

/// Resolve the child's main-axis flex weight in both arrangement passes.
fn grow_weight(attrs: &Attrs, horizontal: bool) -> f32 {
    if attrs.grow > 0. {
        attrs.grow
    } else {
        let main_sizing = if horizontal { attrs.width } else { attrs.height };
        match main_sizing { Sizing::Grow(weight) => weight, _ => 0. }
    }
}

/// Arrange a Row (`horizontal`) or Column flex line.
fn arrange_line(
    tree: &Tree,
    children: &[NodeId],
    a: &Attrs,
    inner: Rect,
    horizontal: bool,
    desired: &[(f32, f32)],
    boxes: &mut Vec<Rect>,
) {
    let n = children.len();
    if n == 0 {
        return;
    }
    let main_avail = if horizontal { inner.w } else { inner.h };
    let cross_avail = if horizontal { inner.h } else { inner.w };

    // The desired sizes and attributes are immutable throughout arrangement.
    // Sum them in the original order; read each child again when placing it
    // rather than allocating separate base, grow and adjusted size vectors.
    let mut total_base = 0.0f32;
    let mut total_grow = 0.0f32;
    for &c in children {
        let (dw, dh) = desired[c.0 as usize];
        let bmain = if horizontal { dw } else { dh };
        total_base += bmain;
        total_grow += grow_weight(&tree.node(c).attrs, horizontal);
    }
    let gaps = if n > 1 { a.spacing * (n as f32 - 1.0) } else { 0.0 };
    let free = main_avail - total_base - gaps;

    // Grow children absorb positive free space; otherwise it feeds main-align.
    let share_grow = total_grow > 0.0 && free > 0.0;
    let leftover = if share_grow { 0.0 } else { fmax(free, 0.0) };

    let (mut cursor, gap_extra) = distribute(a.main_align, leftover, n);
    let start = if horizontal { inner.x } else { inner.y };
    cursor += start;
    let step_gap = a.spacing + gap_extra;

    for &c in children {
        let ca = &tree.node(c).attrs;
        let (dw, dh) = desired[c.0 as usize];
        let mut main = if horizontal { dw } else { dh };
        if share_grow {
            main += free * grow_weight(ca, horizontal) / total_grow;
        }
        let cross_desired = if horizontal { dh } else { dw };
        let cross_sizing = if horizontal { ca.height } else { ca.width };
        let cross = resolve_cross(cross_sizing, a.cross_align, cross_avail, cross_desired);

        // Clamp the arranged size to the child's own min/max on each axis so
        // stretching or growing can never violate a constraint.
        let (main_min, main_max, cross_min, cross_max) = if horizontal {
            (ca.min_w, ca.max_w, ca.min_h, ca.max_h)
        } else {
            (ca.min_h, ca.max_h, ca.min_w, ca.max_w)
        };
        let main = clamp_opt(main, main_min, main_max);
        let cross = clamp_opt(cross, cross_min, cross_max);
        let cross_pos = cross_offset(a.cross_align, cross_avail, cross);

        let rect = if horizontal {
            Rect { x: cursor, y: inner.y + cross_pos, w: main, h: cross }
        } else {
            Rect { x: inner.x + cross_pos, y: cursor, w: cross, h: main }
        };
        arrange(tree, c, rect, desired, boxes);
        // Advance by the *clamped* main size so a min/max hit leaves no phantom
        // gap (or overlap) before the next sibling.
        cursor += main + step_gap;
    }
}

fn arrange_grid(
    tree: &Tree,
    children: &[NodeId],
    a: &Attrs,
    inner: Rect,
    desired: &[(f32, f32)],
    boxes: &mut Vec<Rect>,
) {
    let n = children.len();
    if n == 0 {
        return;
    }
    let cols = a.columns.max(1) as usize;
    let rows = n.div_ceil(cols);
    let col_w = (inner.w - a.spacing * (cols as f32 - 1.0)) / cols as f32;
    let mut row_h = vec![0.0f32; rows];
    for (i, &c) in children.iter().enumerate() {
        row_h[i / cols] = fmax(row_h[i / cols], desired[c.0 as usize].1);
    }

    let mut y = inner.y;
    for r in 0..rows {
        let mut x = inner.x;
        for cc in 0..cols {
            let idx = r * cols + cc;
            if idx >= n {
                break;
            }
            let child = children[idx];
            let ca = &tree.node(child).attrs;
            let cell_w = fmax(col_w, 0.0);
            let w = clamp_opt(resolve_fill(ca.width, cell_w), ca.min_w, ca.max_w);
            let h = clamp_opt(resolve_fill(ca.height, row_h[r]), ca.min_h, ca.max_h);
            let rect = Rect {
                x: x + cross_offset(a.main_align, cell_w, w),
                y: y + cross_offset(a.cross_align, row_h[r], h),
                w,
                h,
            };
            arrange(tree, child, rect, desired, boxes);
            x += col_w + a.spacing;
        }
        y += row_h[r] + a.spacing;
    }
}

// ---- sizing helpers -----------------------------------------------------

/// Resolve a sizing against available space, defaulting to `content` (Auto/Grow
/// fall back to content when measuring).
fn resolve(s: Sizing, avail: f32, content: f32) -> f32 {
    match s {
        Sizing::Auto | Sizing::Grow(_) => content,
        Sizing::Px(v) => v,
        Sizing::Pct(p) => p * avail,
    }
}

/// Resolve a sizing where Auto/Grow fill the available space (Stack children).
fn resolve_fill(s: Sizing, avail: f32) -> f32 {
    match s {
        Sizing::Auto | Sizing::Grow(_) => avail,
        Sizing::Px(v) => v,
        Sizing::Pct(p) => p * avail,
    }
}

/// Cross-axis size for a flex child: stretch fills the line unless the child has
/// an explicit size.
fn resolve_cross(s: Sizing, cross_align: Align, avail: f32, desired: f32) -> f32 {
    match s {
        Sizing::Px(v) => v,
        Sizing::Pct(p) => p * avail,
        Sizing::Auto | Sizing::Grow(_) => {
            if cross_align == Align::Stretch {
                avail
            } else {
                desired
            }
        }
    }
}

/// Offset of a `size`-wide item within `avail` for a simple alignment.
fn cross_offset(align: Align, avail: f32, size: f32) -> f32 {
    match align {
        Align::Center | Align::SpaceAround | Align::SpaceBetween => fmax(avail - size, 0.0) * 0.5,
        Align::End => fmax(avail - size, 0.0),
        Align::Start | Align::Stretch => 0.0,
    }
}

/// Starting offset and inter-item extra gap for distributing `leftover` main
/// space among `n` items under a main-axis alignment.
fn distribute(align: Align, leftover: f32, n: usize) -> (f32, f32) {
    if leftover <= 0.0 || n == 0 {
        return (0.0, 0.0);
    }
    match align {
        Align::Start | Align::Stretch => (0.0, 0.0),
        Align::Center => (leftover * 0.5, 0.0),
        Align::End => (leftover, 0.0),
        Align::SpaceBetween => {
            if n > 1 {
                (0.0, leftover / (n as f32 - 1.0))
            } else {
                (leftover * 0.5, 0.0)
            }
        }
        Align::SpaceAround => {
            let gap = leftover / n as f32;
            (gap * 0.5, gap)
        }
    }
}

fn clamp_opt(v: f32, min: Option<f32>, max: Option<f32>) -> f32 {
    let mut r = v;
    if let Some(mx) = max {
        r = fmin(r, mx);
    }
    if let Some(mn) = min {
        r = fmax(r, mn);
    }
    r
}

#[inline]
fn fmax(a: f32, b: f32) -> f32 {
    if a > b {
        a
    } else {
        b
    }
}

#[inline]
fn fmin(a: f32, b: f32) -> f32 {
    if a < b {
        a
    } else {
        b
    }
}

