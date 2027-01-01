#![cfg(test)]
extern crate alloc;
#[path="../../../../../userspace/system_apps/pbc/src/manifest.rs"] mod manifest;
#[path="../../../../../userspace/system_apps/pbc/src/zlib_tar.rs"] mod zlib_tar;
use dunit_tls_core::crypto::sha256;
const REVIEW:&str=include_str!("../../source-review.json");
fn raw()->Vec<u8>{
    let bytes=std::fs::read(std::env::var("DUNIT_ZLIB_ARCHIVE").expect("exact reviewed archive")).unwrap();
    assert_eq!(bytes.len(),1_569_180);
    assert_eq!(sha256(&bytes),manifest::digest("b19d5724a253e50dee58620937ed1ca4e1fa2e6305baa18375afd56f2a2b9355").unwrap());
    let tar=dunit_http_core::inflate::inflate_gzip(&bytes,zlib_tar::TAR_SIZE).unwrap();
    assert_eq!(sha256(&tar),manifest::digest("ebd8c9792a14ce06a0914990bdcfc8b59949653904fa35676a81f5ae7b63000f").unwrap());
    tar
}
fn size(h:&[u8])->usize{usize::from_str_radix(core::str::from_utf8(&h[124..135]).unwrap(),8).unwrap()}
fn records(t:&[u8])->Vec<usize>{
    let mut at=0;let mut v=vec![];
    while t[at..at+512].iter().any(|&b|b!=0) {
        v.push(at);at+=512+((size(&t[at..at+512])+511)&!511);
    }
    assert_eq!(v.len(),311);assert_eq!(t.len()-at,1536);v
}
fn name(t:&[u8],at:usize)->&str{let field=&t[at..at+100];let end=field.iter().position(|&b|b==0).unwrap();core::str::from_utf8(&field[..end]).unwrap()}
fn at(t:&[u8],n:&str)->usize{records(t).into_iter().find(|&at|name(t,at)==n).unwrap()}
fn checksum(t:&mut[u8],at:usize){
    let h=&mut t[at..at+512];h[148..156].fill(b' ');
    let total:usize=h.iter().map(|&b|b as usize).sum();
    let x=format!("{total:07o}");assert_eq!(x.len(),7);h[148..155].copy_from_slice(x.as_bytes());h[155]=0;
}
fn change_name(t:&mut[u8],at:usize,n:&str){t[at..at+100].fill(0);t[at..at+n.len()].copy_from_slice(n.as_bytes());checksum(t,at)}
fn rejected(t:&[u8]){let tree=manifest::parse_zlib_source(REVIEW.as_bytes()).unwrap();assert!(zlib_tar::select(t,&tree).is_err());}
#[test]
fn exact_archive_selects_only_reviewed_flat_files(){
    let t=raw();let tree=manifest::parse_zlib_source(REVIEW.as_bytes()).unwrap();
    let s=zlib_tar::select(&t,&tree).unwrap();
    assert_eq!(s.len(),29);assert_eq!(s["crc32.h"].len(),591749);
    assert!(s.contains_key("example.c")&&!s.contains_key("test/example.c"));
    assert!(!s.contains_key("configure")&&!s.contains_key("Makefile.in"));
}
#[test] fn exact_extent_and_zero_termination(){
    let mut t=raw();rejected(&t[..t.len()-512]);let last=t.len()-1;t[last]=1;rejected(&t);
}
#[test] fn global_pax_is_not_a_general_metadata_parser(){
    let mut t=raw();t[512+11]^=1;rejected(&t);
    let mut t=raw();t[156]=b'x';checksum(&mut t,0);rejected(&t);
}
#[test] fn unsupported_record_and_link_name(){
    let mut t=raw();let a=at(&t,"madler-zlib-99623ef/LICENSE");t[a+156]=b'2';checksum(&mut t,a);rejected(&t);
    let mut t=raw();let a=at(&t,"madler-zlib-99623ef/LICENSE");t[a+157]=b'x';checksum(&mut t,a);rejected(&t);
}
#[test] fn prefix_and_duplicate_names(){
    let mut t=raw();let a=at(&t,"madler-zlib-99623ef/.cmake-format.yaml");change_name(&mut t,a,"madler-zlib-99623ef/../other");rejected(&t);
    let mut t=raw();let a=at(&t,"madler-zlib-99623ef/.cmake-format.yaml");change_name(&mut t,a,"madler-zlib-99623ef/LICENSE");rejected(&t);
    let mut t=raw();let a=at(&t,"madler-zlib-99623ef/.github/");change_name(&mut t,a,"madler-zlib-99623ef/.github");rejected(&t);
}
#[test] fn checksum_number_and_padding_guards(){
    let mut t=raw();t[100]^=1;rejected(&t);
    let mut t=raw();t[124]=b'8';checksum(&mut t,0);rejected(&t);
    let mut t=raw();t[512+52]=1;rejected(&t);
    let mut t=raw();let a=at(&t,"madler-zlib-99623ef/LICENSE");t[a+345]=b'x';checksum(&mut t,a);rejected(&t);
}
#[test] fn exact_selected_content_and_inventory(){
    let mut t=raw();let a=at(&t,"madler-zlib-99623ef/LICENSE");t[a+512]^=1;rejected(&t);
    let mut t=raw();let a=at(&t,"madler-zlib-99623ef/test/example.c");change_name(&mut t,a,"madler-zlib-99623ef/test/not-selected.c");rejected(&t);
}
