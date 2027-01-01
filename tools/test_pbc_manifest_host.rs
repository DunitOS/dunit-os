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

#[test]
fn compact_sdk_is_explicit_and_never_relaxes_full_profile() {
    use manifest::SourceSdk;
    fn inventory(n:usize)->String {
        let rows=(0..n).map(|i|format!(r#"{{"path":"/clang-sdk/include/f{i:04}.h","sha256":"{PIN}"}}"#)).collect::<Vec<_>>();
        format!("[{}]",rows.join(","))
    }
    let compact=inventory(560);let full=inventory(2252);
    assert_eq!(manifest::parse_sdk(compact.as_bytes(),SourceSdk::CompactC).unwrap().len(),560);
    assert_eq!(manifest::parse_sdk(full.as_bytes(),SourceSdk::Full).unwrap().len(),2252);
    assert!(manifest::parse_sdk(compact.as_bytes(),SourceSdk::Full).is_err());
    assert!(manifest::parse_sdk(full.as_bytes(),SourceSdk::CompactC).is_err());
    assert!(manifest::parse_sdk(inventory(559).as_bytes(),SourceSdk::CompactC).is_err());
}

#[test]
fn source_review_cannot_cross_profiles() {
    use manifest::SourceSdk;
    let rows=["blocksort.c","huffman.c","crctable.c","randtable.c","compress.c","decompress.c","bzlib.c","bzip2.c","bzlib.h","bzlib_private.h","LICENSE"].into_iter()
        .map(|path|format!(r#"{{"path":"{path}","sha256":"{PIN}","size":1}}"#)).collect::<Vec<_>>().join(",");
    for (profile,other) in [(SourceSdk::Full,SourceSdk::CompactC),(SourceSdk::CompactC,SourceSdk::Full)] {
        let raw=format!(r#"{{"format":1,"kind":"offline-source-review","name":"bzip2","origin":"dunit","target":"x86_64","plan_sha256":"618e8eef5436c27bcdf41ade5777138ea1c3281ccec68b39e490fac637c00f59","sdk_sha256":"{}","abi_sha256":"cc71f26bb443a90817cb52179c141ed136e5bbd4bcfddc232d8bf54894c1bf01","source_sha256":"ab5a03176ee106d3f0fa90e381da478ddae405918153cca248e682cd0c4a2269","files":[{rows}]}}"#,profile.pin());
        assert_eq!(manifest::parse_source(raw.as_bytes(),profile).unwrap().len(),11);
        assert!(manifest::parse_source(raw.as_bytes(),other).is_err());
    }
}

#[test]
fn zlib_source_is_a_distinct_exact_compact_recipe() {
    let source=include_str!("fixtures/pbc_source_zlib/source-review.json");
    let checked=manifest::parse_zlib_source(source.as_bytes()).unwrap();
    assert_eq!(checked.len(),29);
    assert!(matches!(checked["crc32.h"],manifest::Node::File(ref f) if f.size==591749));
    assert!(manifest::parse_source(source.as_bytes(),manifest::SourceSdk::CompactC).is_err());
    for candidate in [
        source.replace("\"name\":\"zlib\"","\"name\":\"bzip2\""),
        source.replace("\"size\":591749","\"size\":591750"),
        source.replace("\"path\":\"example.c\"","\"path\":\"test/example.c\""),
        source.replace("\"path\":\"zutil.h\"","\"path\":\"zlib.h\""),
        source.replace("\"path\":\"zlib.pc.in\"","\"path\":\"configure\""),
        source.replace("10cd7e3b53c34959f69727e8323ef6db16a2eb1a11c2389dbf637fe0733e5f4b","12955f582754713ff9558d39892664b841eb07593ae1a469f5e8f4fc2e31d650"),
    ] {
        assert!(manifest::parse_zlib_source(candidate.as_bytes()).is_err());
    }
}
