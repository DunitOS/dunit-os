#![allow(dead_code)]
extern crate alloc;
#[path="../userspace/system_apps/pbc/src/search.rs"] mod search;
#[path="../userspace/system_apps/pbc/src/fetch_source_policy.rs"] mod fetch_source_policy;

#[test]
fn routes_use_exact_archive_pins() {
    use fetch_source_policy::*;
    let c=search::Snapshot::parse(search::INDEX).unwrap();
    let pin=recipe_pin(&c,"bzip2").unwrap();
    for raw in [PUBLIC, FIXTURE] {
        let s=core::str::from_utf8(raw).unwrap();
        let size=format!("size={SOURCE_SIZE}");
        assert_eq!(s.lines().count(),4);
        assert!(s.ends_with('\n'));
        assert_eq!(s.lines().nth(2),Some(size.as_str()));
        assert_eq!(s.lines().nth(3).unwrap(),format!("sha256={pin}"));
    }
}
