//! Host-only cascade precedence and allocation regression tests.
//! No allocator timing or raster/guest assumptions.

use dunit_style::cascade::NodeStyle;
use dunit_style::{parse, Cascade, Declaration, Rule, Selector, Style, Stylesheet, Value, GREEN_TEA_DSS};
use std::collections::BTreeMap;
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


fn cascade(sheets: &[Stylesheet]) -> Cascade {
    let mut c = Cascade::new();
    for sheet in sheets {
        c.push(sheet.clone());
    }
    c
}

// The original sorted forward overlay. An explicit rule index represents
// stable encounter order when two public Rule::order fields are identical.
fn ordered(sheets: &[Stylesheet], node: &NodeStyle<'_>) -> Vec<(usize, usize)> {
    let mut rules = Vec::new();
    for (li, sheet) in sheets.iter().enumerate() {
        for (ri, rule) in sheet.rules.iter().enumerate() {
            if rule.selector.matches(node) {
                rules.push((rule.selector.specificity(), li, rule.order, ri));
            }
        }
    }
    rules.sort_by_key(|&(specificity, li, order, ri)| (specificity, li, order, ri));
    rules.into_iter().map(|(_, li, _, ri)| (li, ri)).collect()
}

fn legacy(sheets: &[Stylesheet], node: &NodeStyle<'_>) -> BTreeMap<String, Value> {
    let mut result = BTreeMap::new();
    for (li, ri) in ordered(sheets, node) {
        for decl in &sheets[li].rules[ri].declarations {
            result.insert(decl.property.clone(), decl.value.clone());
        }
    }
    result
}

fn assert_value_bits(actual: &Value, expected: &Value) {
    match (actual, expected) {
        (Value::Number(a), Value::Number(b)) | (Value::Duration(a), Value::Duration(b)) => {
            assert_eq!(a.to_bits(), b.to_bits());
        }
        (Value::List(a), Value::List(b)) => {
            assert_eq!(a.len(), b.len());
            for (a, b) in a.iter().zip(b) {
                assert_value_bits(a, b);
            }
        }
        _ => assert_eq!(actual, expected),
    }
}

fn assert_style_bits(actual: &Style, expected: &BTreeMap<String, Value>) {
    assert_eq!(actual.len(), expected.len());
    for (name, value) in expected {
        assert_value_bits(actual.get(name).expect("winning property missing"), value);
    }
    assert!(actual.get("not-a-declared-property").is_none());
}

fn keyword(s: &str) -> Value {
    Value::Keyword(s.into())
}

fn decl(property: &str, value: Value) -> Declaration {
    Declaration { property: property.into(), value }
}

fn button_rule(order: u32, declarations: Vec<Declaration>) -> Rule {
    Rule {
        selector: Selector { element: Some("Button".into()), ..Selector::default() },
        declarations,
        order,
    }
}

#[test]
fn cascade_preserves_priority_and_public_equal_order_ties() {
    // Programmatically constructed stylesheets may carry duplicate or
    // out-of-order order fields. Stable rule order and the last declaration
    // *within* a rule must still break exact ties.
    let first = Stylesheet {
        rules: vec![
            button_rule(7, vec![
                decl("same-key", keyword("earlier-equal-order")),
                decl("source-order", keyword("higher-order")),
                decl("within-rule", keyword("first-of-two")),
                decl("within-rule", keyword("last-of-two")),
            ]),
            button_rule(7, vec![
                decl("same-key", keyword("later-equal-order")),
                decl("nested", Value::List(vec![
                    Value::Number(0.0),
                    keyword("old"),
                ])),
                decl("nested", Value::List(vec![
                    Value::Number(-0.0),
                    Value::List(vec![Value::Duration(f32::from_bits(0x7fc0_0137)), keyword("last")]),
                ])),
            ]),
            button_rule(2, vec![
                decl("source-order", keyword("lower-order-but-later-index")),
                decl("same-key", keyword("lower-order-but-later-index")),
            ]),
        ],
        ..Stylesheet::default()
    };
    let stronger_early_layer = parse("#ok { specificity: id-wins; } Button { layer: early; }").unwrap();
    let later_layer = parse("Button.primary:hover { specificity: class-state-loses; } Button { layer: late; }").unwrap();
    let sheets = [first, stronger_early_layer, later_layer];
    let c = cascade(&sheets);
    let node = NodeStyle { element: "Button", id: Some("ok"), classes: &["primary"], states: &["hover"] };
    let actual = c.resolve(&node);
    assert_style_bits(&actual, &legacy(&sheets, &node));
    assert_eq!(actual.keyword("same-key"), Some("later-equal-order"));
    assert_eq!(actual.keyword("source-order"), Some("higher-order"));
    assert_eq!(actual.keyword("within-rule"), Some("last-of-two"));
    assert_eq!(actual.keyword("specificity"), Some("id-wins"));
    assert_eq!(actual.keyword("layer"), Some("late"));
    let nested = actual.get("nested").unwrap().as_list().unwrap();
    assert_eq!(nested[0].as_number().unwrap().to_bits(), (-0.0f32).to_bits());
    let last = nested[1].as_list().unwrap();
    assert_eq!(last[0].as_duration().unwrap().to_bits(), 0x7fc0_0137);
    assert_eq!(last[1].as_keyword(), Some("last"));
}

#[test]
fn cascade_matches_forward_overlay_for_theme_state_and_class_subsets() {
    let sheets = [
        parse(GREEN_TEA_DSS).unwrap(),
        parse(concat!(
            "Button, Input { padding: 2.5 4.25; padding: 1 2 3 4; custom: alpha beta; } ",
            ".primary { color: #123456; custom: primary-state; } ",
            "Button.primary:hover { custom: hover-primary; } ",
            "#ok { custom: id-wins; } Text { custom: text-only; } ",
            ".muted:focus { custom: focus-muted; } .selected:disabled { radius: -0; }",
        )).unwrap(),
        parse(concat!(
            "Button { custom: later-layer; padding: 8 16; } ",
            ".primary { color: #abcdef; } .selected { color: #113355; } ",
            "Button.primary:hover { custom: later-hover; custom: last-hover; } ",
            "Button:disabled { border-width: 2.125; }",
        )).unwrap(),
    ];
    let c = cascade(&sheets);
    let mut checked = 0;
    for element in ["Button", "Input", "Text", "Panel", "Other"] {
        for id in [None, Some("ok"), Some("other")] {
            for class_bits in 0..8 {
                let classes: Vec<&str> = ["primary", "muted", "selected"].into_iter().enumerate()
                    .filter_map(|(j, name)| ((class_bits & (1 << j)) != 0).then_some(name)).collect();
                for state_bits in 0..8 {
                    let states: Vec<&str> = ["hover", "disabled", "focus"].into_iter().enumerate()
                        .filter_map(|(j, name)| ((state_bits & (1 << j)) != 0).then_some(name)).collect();
                    let node = NodeStyle { element, id, classes: &classes, states: &states };
                    let actual = c.resolve(&node);
                    assert_style_bits(&actual, &legacy(&sheets, &node));
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 960);
    println!("CASCADE_STYLE_PARITY cases={checked}");
}

// The control retains the same matching rules/priority keys (even rules that
// now have no declarations) and the exact positions of all winning values.
// Only known overwritten declarations are removed before any measurement.
fn winners_only(sheets: &[Stylesheet], node: &NodeStyle<'_>) -> (Vec<Stylesheet>, usize, usize, usize) {
    let order = ordered(sheets, node);
    let mut winners = BTreeMap::new();
    let mut declarations = 0;
    for &(li, ri) in &order {
        for (di, d) in sheets[li].rules[ri].declarations.iter().enumerate() {
            winners.insert(d.property.as_str(), (li, ri, di));
            declarations += 1;
        }
    }
    let mut control = sheets.to_vec();
    for &(li, ri) in &order {
        let mut di = 0;
        control[li].rules[ri].declarations.retain(|d| {
            let keep = winners.get(d.property.as_str()) == Some(&(li, ri, di));
            di += 1;
            keep
        });
    }
    assert_eq!(order, ordered(&control, node));
    (control, order.len(), declarations, winners.len())
}

#[test]
fn cascade_resolve_avoids_cloning_overwritten_declarations() {
    let unmatched = vec![parse("Panel { padding: 2 5; }").unwrap()];
    let distinct = vec![
        parse("Button { padding: 2 5; label: first; } .primary { custom: one two; }").unwrap(),
        parse("Button:hover { radius: 3; }").unwrap(),
    ];
    let same_rule = vec![parse(
        "Button { label: first; label: middle; label: final; padding: 1 2; padding: 3 4; padding: 5 6; }",
    ).unwrap()];
    let layered = vec![
        parse("Button { label: first; padding: 1 2; } .primary { label: primary; custom: alpha beta; }").unwrap(),
        parse(concat!(
            "Button { label: weak-later; padding: 3 4; } ",
            ".primary { label: primary-later; custom: newer nested list; } ",
            "Button:hover { label: hovered; padding: 5 6; }",
        )).unwrap(),
    ];
    let theme = vec![parse(GREEN_TEA_DSS).unwrap()];
    let wide_doc = (0..128).map(|i| format!(
        "Button {{ label: word-{i}; padding: {i} 3; custom: some more owned words; }}\n"
    )).collect::<String>();
    let wide = vec![parse(&wide_doc).unwrap()];
    let node = NodeStyle { element: "Button", id: None, classes: &["primary"], states: &["hover"] };
    let mut extra_calls = 0;
    let mut extra_bytes = 0;
    for (label, sheets) in [("unmatched", unmatched), ("distinct", distinct), ("same-rule", same_rule),
                             ("layered", layered), ("theme", theme), ("wide", wide)] {
        let (control, matched, declarations, winners) = winners_only(&sheets, &node);
        // Keep the map within one leaf for deterministic returned storage
        // comparison; no unrelated map rebalancing is being measured.
        assert!(winners <= 7);
        let expected = legacy(&sheets, &node);
        assert_eq!(expected, legacy(&control, &node));
        assert_eq!(winners, expected.len());
        let original = cascade(&sheets);
        let only_winners = cascade(&control);
        let (control_style, reference) = counted(|| black_box(only_winners.resolve(black_box(&node))));
        let (actual_style, actual) = counted(|| black_box(original.resolve(black_box(&node))));
        assert_style_bits(&control_style, &expected);
        assert_style_bits(&actual_style, &expected);
        assert!(actual.calls >= reference.calls && actual.bytes >= reference.bytes);
        let calls = actual.calls - reference.calls;
        let bytes = actual.bytes - reference.bytes;
        println!(
            "{label} matched={matched} declarations={declarations} winners={winners} reference_calls={} reference_bytes={} actual_calls={} actual_bytes={} extra_calls={calls} extra_bytes={bytes}",
            reference.calls, reference.bytes, actual.calls, actual.bytes,
        );
        extra_calls += calls;
        extra_bytes += bytes;
    }
    assert_eq!((extra_calls, extra_bytes), (0, 0), "cascade cloned overwritten declarations");
}
