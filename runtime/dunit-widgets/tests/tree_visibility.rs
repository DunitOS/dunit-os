//! Host-only checks for preorder visibility and the temporary allocation cost
//! of constructing visible tree rows.

use dunit_widgets::selection::ListSelection;
use dunit_widgets::tree::{TreeError, TreeItem, TreeModel, TreeRow, TreeState};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::hint::black_box;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Requests {
    calls: usize,
    bytes: usize,
}

// Requested allocation/reallocation sizes, not retained or peak bytes.
// Count only successful requests on the test's own thread and only while a
// measured operation runs. Model construction and assertions are outside it.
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

// SAFETY: all operations pass the original layout/pointer through to System;
// accounting uses a non-allocating thread-local Cell.
unsafe impl GlobalAlloc for MeasuredAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            record(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            record(layout.size());
        }
        ptr
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let ptr = unsafe { System.realloc(ptr, layout, new_size) };
        if !ptr.is_null() {
            record(new_size);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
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

fn node(key: &str) -> TreeItem {
    TreeItem::new(key, key)
}

fn forest() -> TreeModel {
    // Children precede their parents and roots are interleaved. Input order,
    // not lexicographic key order, determines the order within each sibling set.
    TreeModel::new(vec![
        node("deep").under("child-a"),
        node("root-b").disabled(true),
        node("child-b").under("root-a"),
        node("leaf-root"),
        node("root-a"),
        node("child-a").under("root-a"),
        node("shadow").under("root-b"),
        node("deep-child").under("deep"),
        node("b-child").under("child-b"),
        node("shadow-deep").under("shadow"),
    ])
    .unwrap()
}

// Reference: independent traversal of the public children slices, recursing
// only into expanded branches. It does not depend on the flattened preorder
// or the previous per-node visibility scratch array.
fn reference(model: &TreeModel, expanded: &BTreeSet<String>) -> Vec<TreeRow> {
    fn walk(
        model: &TreeModel,
        expanded: &BTreeSet<String>,
        siblings: &[usize],
        depth: usize,
        rows: &mut Vec<TreeRow>,
    ) {
        for (position, &index) in siblings.iter().enumerate() {
            let children = model.children(index);
            let open = (!children.is_empty())
                .then(|| expanded.contains(&model.items()[index].item.key));
            rows.push(TreeRow {
                index,
                depth,
                expanded: open,
                position: position + 1,
                siblings: siblings.len(),
            });
            if open == Some(true) {
                walk(model, expanded, children, depth + 1, rows);
            }
        }
    }
    let roots: Vec<_> = (0..model.items().len())
        .filter(|&i| model.parent(i).is_none())
        .collect();
    let mut rows = Vec::new();
    walk(model, expanded, &roots, 0, &mut rows);
    rows
}

fn branches(model: &TreeModel) -> Vec<String> {
    model
        .items()
        .iter()
        .enumerate()
        .filter(|(index, _)| !model.children(*index).is_empty())
        .map(|(_, item)| item.item.key.clone())
        .collect()
}

#[test]
fn visibility_matches_recursive_reference_for_every_forest_expansion_subset() {
    let model = forest();
    let branch_keys = branches(&model);
    assert_eq!(branch_keys.len(), 6);
    let mut checked = 0;
    for mask in 0..(1usize << branch_keys.len()) {
        let mut expanded: BTreeSet<_> = branch_keys
            .iter()
            .enumerate()
            .filter(|(i, _)| mask & (1 << i) != 0)
            .map(|(_, key)| key.clone())
            .collect();
        // Expanding a leaf and a missing key must not affect row geometry.
        expanded.insert("leaf-root".into());
        expanded.insert("missing".into());
        expanded.insert("deep-child".into());
        assert_eq!(model.visible(&expanded), reference(&model, &expanded), "mask={mask}");
        checked += 1;
    }
    assert_eq!(checked, 64);
    let collapsed = model.visible(&BTreeSet::new());
    let keys: Vec<_> = collapsed
        .iter()
        .map(|row| model.items()[row.index].item.key.as_str())
        .collect();
    assert_eq!(keys, ["root-b", "leaf-root", "root-a"]);
    let all: BTreeSet<_> = branch_keys.into_iter().collect();
    let rows = model.visible(&all);
    let shadow = rows.iter().find(|row| row.index == model.index("shadow-deep").unwrap()).unwrap();
    // Inherited disabled state is not a visibility filter.
    assert!(model.item(shadow.index).unwrap().disabled);
}

fn chain(count: usize) -> Vec<TreeItem> {
    (0..count)
        .rev()
        .map(|i| {
            let item = TreeItem::new(format!("c{i}"), format!("c{i}"));
            if i == 0 { item } else { item.under(format!("c{}", i - 1)) }
        })
        .chain(std::iter::once(node("next-root")))
        .collect()
}

#[test]
fn depth_boundary_and_next_root_survive_collapsed_ancestors() {
    let model = TreeModel::new(chain(64)).unwrap();
    let all: BTreeSet<_> = branches(&model).into_iter().collect();
    let rows = model.visible(&all);
    assert_eq!(rows, reference(&model, &all));
    assert_eq!(rows.len(), 65);
    assert_eq!(rows[63].depth, 63);
    assert_eq!(rows[64].depth, 0);
    for closed in 0..63 {
        let mut expanded = all.clone();
        expanded.remove(&format!("c{closed}"));
        let rows = model.visible(&expanded);
        assert_eq!(rows, reference(&model, &expanded), "closed={closed}");
        assert_eq!(rows.len(), closed + 2);
        assert_eq!(rows.last().unwrap().index, model.index("next-root").unwrap());
    }
    assert_eq!(TreeModel::new(chain(65)), Err(TreeError::DepthLimit));
}

#[test]
fn selection_retain_keeps_promotion_and_disabled_ancestor_semantics() {
    let model = forest();
    let mut state = TreeState {
        expanded: ["root-a", "deep", "missing", "deep-child"].into_iter().map(String::from).collect(),
        selection: ListSelection {
            current: Some("deep-child".into()),
            anchor: Some("deep-child".into()),
            selected: ["deep-child", "child-b"].into_iter().map(String::from).collect(),
        },
    };
    // child-a is visible but closed, hiding deep and deep-child.
    state.retain(&model);
    assert_eq!(state.selection.current.as_deref(), Some("child-a"));
    assert_eq!(state.selection.anchor.as_deref(), Some("child-a"));
    assert_eq!(
        state.selection.selected,
        ["child-a", "child-b"].into_iter().map(String::from).collect()
    );
    assert_eq!(
        state.expanded,
        ["root-a", "deep"].into_iter().map(String::from).collect()
    );

    let mut disabled = TreeState {
        expanded: ["root-b", "shadow"].into_iter().map(String::from).collect(),
        selection: ListSelection {
            current: Some("shadow-deep".into()),
            anchor: Some("shadow".into()),
            selected: ["shadow"].into_iter().map(String::from).collect(),
        },
    };
    disabled.retain(&model);
    assert_eq!(disabled.selection, ListSelection::default());
}

fn wide(children: usize) -> TreeModel {
    let mut items = vec![node("root")];
    items.extend((0..children).map(|i| TreeItem::new(format!("child-{i}"), "child").under("root")));
    TreeModel::new(items).unwrap()
}

#[test]
fn constructing_visible_rows_needs_only_the_returned_vector_allocations() {
    let empty = TreeModel::new(vec![]).unwrap();
    let forest = forest();
    let small = wide(3);
    let large = wide(4096);
    let none = BTreeSet::new();
    let mixed = ["root-a", "child-a"].into_iter().map(String::from).collect();
    let all = branches(&forest).into_iter().collect();
    let wide_open = ["root"].into_iter().map(String::from).collect();
    let mut extra_calls = 0;
    let mut extra_bytes = 0;
    for (label, model, expanded) in [
        ("empty", &empty, &none),
        ("forest-mixed", &forest, &mixed),
        ("forest-open", &forest, &all),
        ("small-collapsed", &small, &none),
        ("large-collapsed", &large, &none),
        ("large-open", &large, &wide_open),
    ] {
        let oracle = reference(model, expanded);
        let (returned_only, reference_requests) = counted(|| {
            let mut rows = Vec::new();
            for &row in &oracle {
                rows.push(black_box(row));
            }
            black_box(rows)
        });
        let (actual, requests) = counted(|| black_box(model.visible(black_box(expanded))));
        assert_eq!(actual, returned_only, "{label}");
        assert_eq!(actual, oracle, "{label}");
        assert!(requests.calls >= reference_requests.calls && requests.bytes >= reference_requests.bytes);
        let calls = requests.calls - reference_requests.calls;
        let bytes = requests.bytes - reference_requests.bytes;
        println!(
            "{label} nodes={} visible={} returned_calls={} returned_bytes={} actual_calls={} actual_bytes={} extra_calls={calls} extra_bytes={bytes}",
            model.items().len(), actual.len(), reference_requests.calls, reference_requests.bytes,
            requests.calls, requests.bytes
        );
        extra_calls += calls;
        extra_bytes += bytes;
    }
    assert_eq!((extra_calls, extra_bytes), (0, 0), "visibility allocated auxiliary storage");
}
