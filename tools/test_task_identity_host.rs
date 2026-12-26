//! Source-backed common allocator and bounded registry tests. Native owner
//! resource retirement is separately covered by test_arm_switch_host and
//! actual ARM QEMU; this does not assert a global ARM Process table.
#[path = "../kernel/src/task_identity.rs"]
mod task_identity;
use std::sync::Arc;
use task_identity::{BoundedRegistry, IdentitySequence};

#[test]
fn concurrent_allocators_never_alias_active_or_retired_identity() {
    let sequence = Arc::new(IdentitySequence::new());
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let seq = sequence.clone();
            std::thread::spawn(move || {
                (0..4000)
                    .map(|_| seq.allocate().unwrap().raw())
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let mut all: Vec<_> = threads
        .into_iter()
        .flat_map(|t| t.join().unwrap())
        .collect();
    all.sort_unstable();
    assert_eq!(all, (1..=32000).collect::<Vec<_>>());
    assert_eq!(sequence.allocate().unwrap().raw(), 32001);
}

#[test]
fn exhaustion_never_wraps_to_zero_or_recycles() {
    let seq = IdentitySequence::near_exhaustion();
    assert_eq!(seq.allocate().unwrap().raw(), u64::MAX - 1);
    assert!(seq.allocate().is_none());
    assert!(seq.allocate().is_none());
}

#[test]
fn bounded_registry_moves_backing_out_exactly_and_reuses_only_storage() {
    static SEQ: IdentitySequence = IdentitySequence::new();
    let mut registry = BoundedRegistry::<String, 2>::new(&SEQ);
    let a = registry.insert("first".into()).unwrap();
    let b = registry.insert("second".into()).unwrap();
    assert_eq!(registry.insert("full".into()), Err("full".into()));
    assert_eq!(registry.get(a).unwrap(), "first");
    registry.get_mut(b).unwrap().push('!');
    assert_eq!(registry.remove(a).unwrap(), "first");
    assert!(registry.remove(a).is_none());
    let c = registry.insert("third".into()).unwrap();
    assert_eq!(c.raw(), b.raw() + 1); // capacity failure consumed no identity
    assert!(registry.get(a).is_none());
    assert_eq!(registry.get(b).unwrap(), "second!");
    assert_eq!(registry.get(c).unwrap(), "third");
    assert_eq!(registry.iter().count(), 2);
    for (_, v) in registry.iter_mut() {
        v.push('?');
    }
    assert_eq!(registry.remove(c).unwrap(), "third?");
    assert_eq!(registry.remove(b).unwrap(), "second!?");
    assert!(registry.is_empty());
}
