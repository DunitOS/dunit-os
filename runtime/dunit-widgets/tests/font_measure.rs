//! Host-only checks that intrinsic font measurement preserves the old layout
//! result while no longer allocating the positioned glyph vector.

use dunit_text::Font;
use dunit_widgets::{FontMeasure, TextMeasure};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;

// Count only successful allocation/reallocation calls on the current thread
// during an explicitly scoped operation. Font parsing, assertion formatting,
// parallel test threads, and test harness setup are outside the measured scope.
thread_local! {
    static ALLOCATIONS: Cell<Option<usize>> = const { Cell::new(None) };
}

fn record_allocation() {
    let _ = ALLOCATIONS.try_with(|count| {
        if let Some(value) = count.get() {
            count.set(Some(value.saturating_add(1)));
        }
    });
}

struct MeasuredAllocator;

// SAFETY: all allocation operations forward the original layout/pointer
// unchanged to System. The thread-local accounting never allocates itself.
unsafe impl GlobalAlloc for MeasuredAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            record_allocation();
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            record_allocation();
        }
        ptr
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let ptr = unsafe { System.realloc(ptr, layout, new_size) };
        if !ptr.is_null() {
            record_allocation();
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }
}

#[global_allocator]
static ALLOCATOR: MeasuredAllocator = MeasuredAllocator;

fn counted<T>(operation: impl FnOnce() -> T) -> (T, usize) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            ALLOCATIONS.with(|count| count.set(None));
        }
    }

    ALLOCATIONS.with(|count| {
        assert!(count.get().is_none(), "measurement scopes must not nest");
        count.set(Some(0));
    });
    let _reset = Reset;
    let result = operation();
    let allocations = ALLOCATIONS.with(|count| count.get().unwrap());
    (result, allocations)
}

fn load_font(name: &str) -> Font {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/fonts")
        .join(name);
    Font::parse(std::fs::read(path).expect("bundled font must be readable"))
        .expect("bundled font must parse")
}

fn bits(pair: (f32, f32)) -> (u32, u32) {
    (pair.0.to_bits(), pair.1.to_bits())
}

fn legacy(font: &Font, text: &str, px: f32) -> (f32, f32) {
    let (_glyphs, width) = font.layout_line(text, px);
    (width, font.line_metrics(px).line_height())
}

#[test]
fn intrinsic_font_measure_matches_legacy_geometry_bit_for_bit() {
    let long = "Wi é e\u{301} Ж س \u{10ffff} ".repeat(128);
    let labels = [
        "",
        "Widget label",
        " \t  ",
        "AV iW",
        "é e\u{301}",
        "Ж سَلَام",
        "A\u{10ffff}Z",
        long.as_str(),
    ];
    // Negative/zero sizes are not normally used by widgets, but preserve
    // the old function's finite-input arithmetic even for those callers.
    let sizes = [-1.25, 0., f32::MIN_POSITIVE, 0.125, 13.25, 16., 31.75, 96.];
    for name in ["DejaVuSans.ttf", "DejaVuSansMono.ttf"] {
        let font = load_font(name);
        assert_eq!(font.glyph_index('\u{10ffff}').0, 0);
        let measure = FontMeasure { font: &font };
        for text in labels {
            for px in sizes {
                assert_eq!(
                    bits(measure.measure(text, px)),
                    bits(legacy(&font, text, px)),
                    "font={name}, text={text:?}, px={px}"
                );
            }
        }
    }
}

#[test]
fn intrinsic_font_measure_avoids_the_legacy_position_vector_allocations() {
    let long = "Wi é e\u{301} Ж \u{10ffff} ".repeat(128);
    let mut total_measure_allocations = 0usize;
    for name in ["DejaVuSans.ttf", "DejaVuSansMono.ttf"] {
        let font = load_font(name);
        let measure = FontMeasure { font: &font };
        for text in ["", "Widget label", "A\u{10ffff}Z", long.as_str()] {
            let px = 13.25;
            // Keep the vector observable past the allocation scope to give
            // the old layout_line reference the same work as before.
            let ((glyphs, width), legacy_allocations) =
                counted(|| black_box(font.layout_line(black_box(text), px)));
            black_box(&glyphs);
            if text.is_empty() {
                assert_eq!(legacy_allocations, 0);
            } else {
                assert!(
                    legacy_allocations > 0,
                    "legacy layout did not allocate for nonempty text"
                );
            }
            let (measured, allocations) =
                counted(|| black_box(measure.measure(black_box(text), px)));
            assert_eq!(bits(measured), bits((width, font.line_metrics(px).line_height())));
            println!(
                "font={name} chars={} legacy_allocations={legacy_allocations} measure_allocations={allocations}",
                text.chars().count()
            );
            total_measure_allocations += allocations;
        }
    }
    assert_eq!(total_measure_allocations, 0, "intrinsic measurement allocated");
}
