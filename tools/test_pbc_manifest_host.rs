//! Exercise the real bounded native manifest parser, including declarations.
extern crate alloc;
#[path="../userspace/system_apps/pbc/src/manifest.rs"]
mod manifest;
const PIN:&str="1111111111111111111111111111111111111111111111111111111111111111";
fn review(flag:&str)->String{
    format!(r#"{{"format":1,"kind":"offline-stage-review","target":"x86_64","plan_sha256":"{PIN}","sdk_sha256":"{PIN}","abi_sha256":"{PIN}","packages":[{{"name":"demo","files":[{{"path":"app/demo","size":1,"sha256":"{PIN}","executable":{flag}}},{{"path":"system/lib/demo.a","size":2,"sha256":"{PIN}","executable":false}}]}}]}}"#)
}
#[test]
fn executable_declarations_are_not_inferred_from_paths(){
    let raw=review("true");let parsed=manifest::parse(raw.as_bytes(),"x86_64").unwrap();
    assert_eq!(parsed.files,2);assert_eq!(parsed.bytes,3);
    assert!(parsed.executables.contains(&("demo","app/demo")));
    assert!(!parsed.executables.contains(&("demo","system/lib/demo.a")));
    let raw=review("false");let parsed=manifest::parse(raw.as_bytes(),"x86_64").unwrap();
    assert!(parsed.executables.is_empty());
    assert!(manifest::parse(review("1").as_bytes(),"x86_64").is_err());
}
