//! Host-only flex layout regression and allocation checks. No external
//! source, allocator timing, or renderer/guest assumptions.

use dunit_ui::layout::measure_subtree;
use dunit_ui::tree::TreeBuilder;
use dunit_ui::{layout_measured, parse, Align, Attrs, Edges, Kind, NodeId, Rect, Sizing, Tree};
use std::alloc::{GlobalAlloc, Layout as AllocLayout, System};
use std::cell::Cell;
use std::hint::black_box;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Requests {
    calls: usize,
    bytes: usize,
}

thread_local! {
    static REQUESTS: Cell<Option<Requests>> = const { Cell::new(None) };
}

fn record(size: usize) {
    let _ = REQUESTS.try_with(|count| {
        if let Some(old) = count.get() {
            count.set(Some(Requests {
                calls: old.calls.saturating_add(1),
                bytes: old.bytes.saturating_add(size),
            }));
        }
    });
}

struct MeasuredAllocator;

// SAFETY: all allocator operations forward the original layout/pointer
// unchanged to System. Scoped per-thread accounting does not allocate.
unsafe impl GlobalAlloc for MeasuredAllocator {
    unsafe fn alloc(&self, layout: AllocLayout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            record(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: AllocLayout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            record(layout.size());
        }
        ptr
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: AllocLayout, new_size: usize) -> *mut u8 {
        let ptr = unsafe { System.realloc(ptr, layout, new_size) };
        if !ptr.is_null() {
            record(new_size);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: AllocLayout) {
        unsafe { System.dealloc(ptr, layout) };
    }
}

#[global_allocator]
static ALLOCATOR: MeasuredAllocator = MeasuredAllocator;

fn counted<T>(operation: impl FnOnce() -> T) -> (T, Requests) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            REQUESTS.with(|count| count.set(None));
        }
    }

    REQUESTS.with(|count| {
        assert!(count.get().is_none(), "measurement scopes must not nest");
        count.set(Some(Requests::default()));
    });
    let _reset = Reset;
    let value = operation();
    let requests = REQUESTS.with(|count| count.get().unwrap());
    (value, requests)
}

fn bits(r: Rect) -> [u32; 4] {
    [r.x.to_bits(), r.y.to_bits(), r.w.to_bits(), r.h.to_bits()]
}

fn intrinsic(id: NodeId) -> (f32, f32) {
    (((id.0 % 7) as f32 + 1.) * 2.125, ((id.0 % 5) as f32 + 1.) * 1.375)
}

// Scalar reference of the original flex arrange path. Intrinsic measurement
// is deliberately delegated to the unchanged public subtree measurer; all
// main/cross-axis distribution below is independent of the current arrange
// implementation, retaining the former separate base/weight vectors.
fn max(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}
fn min(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}
fn clamp(mut v: f32, low: Option<f32>, high: Option<f32>) -> f32 {
    if let Some(high) = high {
        v = min(v, high);
    }
    if let Some(low) = low {
        v = max(v, low);
    }
    v
}
fn cross_size(sizing: Sizing, align: Align, avail: f32, desired: f32) -> f32 {
    match sizing {
        Sizing::Px(v) => v,
        Sizing::Pct(p) => p * avail,
        Sizing::Auto | Sizing::Grow(_) => {
            if align == Align::Stretch { avail } else { desired }
        }
    }
}
fn offset(align: Align, avail: f32, size: f32) -> f32 {
    match align {
        Align::Center | Align::SpaceAround | Align::SpaceBetween => max(avail - size, 0.) * 0.5,
        Align::End => max(avail - size, 0.),
        Align::Start | Align::Stretch => 0.,
    }
}
fn distribution(align: Align, leftover: f32, n: usize) -> (f32, f32) {
    if leftover <= 0. || n == 0 {
        return (0., 0.);
    }
    match align {
        Align::Start | Align::Stretch => (0., 0.),
        Align::Center => (leftover * 0.5, 0.),
        Align::End => (leftover, 0.),
        Align::SpaceBetween => {
            if n > 1 { (0., leftover / (n as f32 - 1.)) } else { (leftover * 0.5, 0.) }
        }
        Align::SpaceAround => {
            let gap = leftover / n as f32;
            (gap * 0.5, gap)
        }
    }
}

fn legacy_flat(tree: &Tree, w: f32, h: f32, horizontal: bool) -> Vec<Rect> {
    let root = tree.node(tree.root());
    let a = &root.attrs;
    let children = &root.children;
    let n = children.len();
    let mut result = vec![Rect { x: 0., y: 0., w, h }];
    if n == 0 {
        return result;
    }
    let inner = Rect {
        x: a.padding.left,
        y: a.padding.top,
        w: max(w - a.padding.horizontal(), 0.),
        h: max(h - a.padding.vertical(), 0.),
    };
    let main_avail = if horizontal { inner.w } else { inner.h };
    let cross_avail = if horizontal { inner.h } else { inner.w };

    let mut desired = Vec::new();
    let mut base = Vec::with_capacity(n);
    let mut grow = Vec::with_capacity(n);
    let mut total_base = 0.0f32;
    let mut total_grow = 0.0f32;
    for &child in children {
        let ca = &tree.node(child).attrs;
        let (dw, dh) = measure_subtree(tree, child, inner.w, inner.h, &intrinsic).unwrap();
        desired.push((dw, dh));
        let bmain = if horizontal { dw } else { dh };
        base.push(bmain);
        total_base += bmain;
        let sizing = if horizontal { ca.width } else { ca.height };
        let weight = if ca.grow > 0. {
            ca.grow
        } else {
            match sizing { Sizing::Grow(weight) => weight, _ => 0. }
        };
        grow.push(weight);
        total_grow += weight;
    }
    let gaps = if n > 1 { a.spacing * (n as f32 - 1.) } else { 0. };
    let free = main_avail - total_base - gaps;
    let mut mains = base;
    let mut leftover = max(free, 0.);
    if total_grow > 0. && free > 0. {
        for i in 0..n {
            mains[i] += free * grow[i] / total_grow;
        }
        leftover = 0.;
    }
    let (mut cursor, gap_extra) = distribution(a.main_align, leftover, n);
    cursor += if horizontal { inner.x } else { inner.y };
    let step_gap = a.spacing + gap_extra;
    for (i, &child) in children.iter().enumerate() {
        let ca = &tree.node(child).attrs;
        let (dw, dh) = desired[i];
        let cross_desired = if horizontal { dh } else { dw };
        let cross_sizing = if horizontal { ca.height } else { ca.width };
        let cross = cross_size(cross_sizing, a.cross_align, cross_avail, cross_desired);
        let (main_min, main_max, cross_min, cross_max) = if horizontal {
            (ca.min_w, ca.max_w, ca.min_h, ca.max_h)
        } else {
            (ca.min_h, ca.max_h, ca.min_w, ca.max_w)
        };
        let main = clamp(mains[i], main_min, main_max);
        let cross = clamp(cross, cross_min, cross_max);
        let cross_pos = offset(a.cross_align, cross_avail, cross);
        result.push(if horizontal {
            Rect { x: cursor, y: inner.y + cross_pos, w: main, h: cross }
        } else {
            Rect { x: inner.x + cross_pos, y: cursor, w: cross, h: main }
        });
        cursor += main + step_gap;
    }
    result
}

fn axis_attrs(horizontal: bool, main: Sizing, cross: Sizing, grow: f32) -> Attrs {
    let (width, height) = if horizontal { (main, cross) } else { (cross, main) };
    Attrs { width, height, grow, ..Attrs::default() }
}

fn flat(horizontal: bool, main_align: Align, cross_align: Align, variant: usize) -> Tree {
    let mut b = TreeBuilder::new();
    let root_attrs = Attrs {
        main_align,
        cross_align,
        spacing: 1.375,
        padding: Edges { top: 1.5, right: 3.75, bottom: 0.75, left: 2.25 },
        ..Attrs::default()
    };
    let root = b.push(None, if horizontal { Kind::Row } else { Kind::Column }, root_attrs, None, None);
    let mut children = match variant {
        0 => vec![],
        1 => vec![axis_attrs(horizontal, Sizing::Px(11.25), Sizing::Auto, 0.)],
        // Exact zero-free-space case at the chosen width/height.
        2 => vec![
            axis_attrs(horizontal, Sizing::Px(11.25), Sizing::Pct(0.25), 0.),
            axis_attrs(horizontal, Sizing::Px(4.5), Sizing::Px(2.375), 0.),
            axis_attrs(horizontal, Sizing::Px(8.125), Sizing::Auto, 0.),
        ],
        _ => vec![
            axis_attrs(horizontal, Sizing::Px(-0.0), Sizing::Px(0.), 0.),
            axis_attrs(horizontal, Sizing::Pct(0.375), Sizing::Pct(0.625), 0.),
            axis_attrs(horizontal, Sizing::Grow(0.75), Sizing::Auto, 0.),
            axis_attrs(horizontal, Sizing::Grow(5.5), Sizing::Grow(1.), 2.25),
            axis_attrs(horizontal, Sizing::Auto, Sizing::Px(7.125), 0.),
        ],
    };
    if variant == 3 {
        children[2].max_w = Some(18.375);
        children[2].max_h = Some(17.25);
        children[3].min_w = Some(5.125);
        children[3].min_h = Some(4.25);
        children[3].padding = Edges { top: 0.25, right: 0.5, bottom: 0.75, left: 1. };
    }
    for attrs in children {
        let child = b.push(None, Kind::Element("Text".into()), attrs, None, Some(root));
        b.add_child(root, child);
    }
    b.finish(root)
}

#[test]
fn flat_flex_geometry_matches_legacy_vectors_bit_for_bit() {
    let alignments = [Align::Start, Align::Center, Align::End, Align::Stretch, Align::SpaceBetween, Align::SpaceAround];
    let mut checked = 0;
    for horizontal in [false, true] {
        let exact = if horizontal { (32.625, 48.375) } else { (48.375, 28.875) };
        let viewports = [(0., 0.), (12.125, 7.625), exact, (187.375, 71.625)];
        for main in alignments {
            for cross in alignments {
                for variant in 0..4 {
                    let tree = flat(horizontal, main, cross, variant);
                    for (w, h) in viewports {
                        let expected = legacy_flat(&tree, w, h, horizontal);
                        let actual = layout_measured(&tree, w, h, &intrinsic);
                        assert_eq!(expected.len(), tree.len());
                        for (node, expected) in tree.iter().zip(expected) {
                            assert_eq!(
                                bits(actual.rect(node.id)), bits(expected),
                                "axis={horizontal}, main={main:?}, cross={cross:?}, variant={variant}, viewport={w}x{h}, node={:?}",
                                node.id
                            );
                        }
                        checked += 1;
                    }
                }
            }
        }
    }
    assert_eq!(checked, 1152);
}

fn witness(label: &str, tree: &Tree, layout: &dunit_ui::Layout) {
    for node in tree.iter() {
        let r = bits(layout.rect(node.id));
        println!("FLEX_WITNESS {label} {} {:08x} {:08x} {:08x} {:08x}", node.id.0, r[0], r[1], r[2], r[3]);
    }
}

#[test]
fn nested_flex_layout_emits_exact_geometry_witnesses() {
    // Includes non-flex containers whose behavior must not be changed, and
    // relayout at a fractional explicit origin as used by compound controls.
    let docs = [
        ("nested", "Column spacing=2.25 padding=3 { Row#r width=grow spacing=1.5 { Text width=18.375 Text grow=2 Text width=25% } Column grow=1 align=center { Text height=5.75 Text height=grow } }"),
        ("overflow", "Row spacing=4.5 padding=1.25 { Column#r width=70 max-width=51.25 { Text height=5 Text grow=1 } Stack width=90 { Row align=end { Text width=11.125 Text width=grow } } }"),
        ("scroll", "Column { Scroll#r spacing=3 height=27 { Row { Text width=50 Text width=22.75 } Column spacing=1.5 { Text height=13.25 Text height=17.75 } } Text height=grow }"),
        ("grid-sibling", "Row spacing=1.5 { Grid#grid columns=2 spacing=2 { Text width=18 height=11 Text height=7.25 Text height=12.5 } Column#r width=grow { Text height=5 Text height=9.125 } }"),
    ];
    for (label, doc) in docs {
        let tree = parse(doc).unwrap();
        let mut layout = layout_measured(&tree, 123.375, 61.625, &intrinsic);
        witness(label, &tree, &layout);
        let row = tree.by_name("r").unwrap();
        assert!(layout.relayout_subtree(
            &tree, row, Rect { x: 7.375, y: 2.625, w: 51.125, h: 29.375 }, &intrinsic
        ));
        witness(&format!("{label}-relayout"), &tree, &layout);
    }
}

#[test]
fn flex_layout_allocates_only_the_unavoidable_desired_and_boxes_vectors() {
    let empty = TreeBuilder::new().finish(NodeId(0));
    let root_only = parse("Row {}").unwrap();
    let single = parse("Row { Text width=9.375 }").unwrap();
    let nested = parse("Column { Row { Text Text Text } Column { Text Text } Stack { Row { Text Text } } Scroll { Column { Text Text Text } } }").unwrap();
    let wide_doc = format!("Row spacing=1.25 {{ {} }}", "Text grow=1 ".repeat(256));
    let wide = parse(&wide_doc).unwrap();
    let mut extra_calls = 0;
    let mut extra_bytes = 0;
    for (label, tree) in [
        ("empty", &empty), ("root-only", &root_only), ("single", &single),
        ("nested", &nested), ("wide", &wide),
    ] {
        let n = tree.len();
        let lines = tree.iter().filter(|node| matches!(node.kind, Kind::Row | Kind::Column) && !node.children.is_empty()).count();
        let line_children: usize = tree.iter().filter(|node| matches!(node.kind, Kind::Row | Kind::Column)).map(|node| node.children.len()).sum();
        let (required, reference) = counted(|| black_box((vec![(0.0f32, 0.0f32); n], vec![Rect::default(); n])));
        black_box(&required);
        let (layout, actual) = counted(|| black_box(layout_measured(black_box(tree), 187.375, 71.625, &intrinsic)));
        black_box(&layout);
        assert!(actual.calls >= reference.calls && actual.bytes >= reference.bytes);
        let calls = actual.calls - reference.calls;
        let bytes = actual.bytes - reference.bytes;
        println!(
            "{label} nodes={n} lines={lines} line_children={line_children} reference_calls={} reference_bytes={} actual_calls={} actual_bytes={} extra_calls={calls} extra_bytes={bytes}",
            reference.calls, reference.bytes, actual.calls, actual.bytes,
        );
        extra_calls += calls;
        extra_bytes += bytes;
    }
    assert_eq!((extra_calls, extra_bytes), (0, 0), "flex arrangement allocated auxiliary vectors");
}
