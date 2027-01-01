//! Strict read-only parser for one pinned GitHub zlib source archive. It is
//! not a general PAX/tar extractor and never creates archive-chosen paths.
use super::manifest::{Node, Result, Tree};
use alloc::collections::{BTreeMap, BTreeSet};
use dunit_tls_core::crypto::sha256;

pub(super) const TAR_SIZE: usize = 3_870_720;
const PREFIX: &str = "madler-zlib-99623ef/";
const PAX: &[u8] = b"52 comment=99623ef7097352da7993ba614161fd6a311e046e\n";

fn number(raw: &[u8]) -> Result<usize> {
    let (last, digits) = raw.split_last().ok_or("empty zlib tar number")?;
    if *last != 0 || digits.is_empty() { return Err("noncanonical zlib tar number"); }
    let mut value=0usize;
    for &b in digits {
        if !(b'0'..=b'7').contains(&b) { return Err("invalid zlib tar number"); }
        value=value.checked_mul(8).and_then(|n|n.checked_add((b-b'0') as usize)).ok_or("zlib tar number overflow")?;
    }
    Ok(value)
}
struct Record<'a> { name: &'a str, kind: u8, data: &'a [u8], next: usize }
fn record(tar: &[u8], at: usize) -> Result<Record<'_>> {
    let begin=at.checked_add(512).ok_or("zlib tar header extent")?;
    let header=tar.get(at..begin).ok_or("truncated zlib tar header")?;
    if &header[257..265]!=b"ustar\x0000" || header[157..257].iter().any(|&b|b!=0)
        || header[345..500].iter().any(|&b|b!=0) {
        return Err("unsupported zlib tar header");
    }
    let expected=number(&header[148..156])?;
    let checksum:usize=header.iter().enumerate().map(|(i,&b)|if (148..156).contains(&i){32}else{b as usize}).sum();
    if checksum!=expected { return Err("zlib tar header checksum"); }
    let raw=&header[..100];
    let end=raw.iter().position(|&b|b==0).ok_or("unterminated zlib tar name")?;
    if end==0 || end>86 || raw[end..].iter().any(|&b|b!=0) { return Err("zlib tar name extent"); }
    let name=core::str::from_utf8(&raw[..end]).map_err(|_|"invalid zlib tar name")?;
    let size=number(&header[124..136])?;
    if size>1024*1024 { return Err("zlib tar member size limit"); }
    let end=begin.checked_add(size).filter(|&n|n<=tar.len()).ok_or("zlib tar member extent")?;
    let next=end.checked_add(511).map(|n|n&!511).filter(|&n|n<=tar.len()).ok_or("zlib tar padding extent")?;
    if tar[end..next].iter().any(|&b|b!=0) { return Err("zlib tar padding"); }
    Ok(Record{name,kind:header[156],data:&tar[begin..end],next})
}
fn safe_relative(path:&str)->bool {
    !path.is_empty()&&path.split('/').all(|c|!c.is_empty()&&!matches!(c,"."|"..")&&
        c.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'|b'+')))
}

/// All 311 expected records, the exact commit-comment PAX record and
/// selected content are checked before the caller can create any file.
pub(super) fn select<'a>(tar:&'a [u8], tree:&Tree<'_>)->Result<BTreeMap<&'a str,&'a [u8]>> {
    if tar.len()!=TAR_SIZE { return Err("zlib tar extent"); }
    let pax=record(tar,0)?;
    if pax.name!="pax_global_header"||pax.kind!=b'g'||pax.data!=PAX {
        return Err("zlib tar global PAX comment");
    }
    let root=record(tar,pax.next)?;
    if root.name!=PREFIX||root.kind!=b'5'||!root.data.is_empty(){return Err("zlib tar root directory")}
    let mut at=root.next;
    let mut all=BTreeSet::new();
    let mut selected=BTreeMap::new();
    let mut dirs=1u32;
    let mut files=0u32;
    // The global comment is never interpreted. Only one root directory plus
    // 38 subordinate directories and 271 regular files may follow it.
    for _ in 0..309 {
        let r=record(tar,at)?;
        at=r.next;
        let relative=r.name.strip_prefix(PREFIX).ok_or("zlib tar root prefix")?;
        let path=match r.kind {
            b'5' if r.data.is_empty()=>{
                dirs+=1;
                relative.strip_suffix('/').ok_or("zlib tar directory suffix")?
            },
            b'0' if !relative.ends_with('/')=>{files+=1;relative},
            _=>return Err("unsupported zlib tar record"),
        };
        if !safe_relative(path)||!all.insert(path){return Err("unsafe or duplicate zlib tar path")}
        if r.kind==b'0' {
            let leaf=if path=="test/example.c"{"example.c"}else{path};
            if !leaf.contains('/') {
                if let Some(node)=tree.get(leaf) {
                    let Node::File(file)=node else{return Err("zlib source inventory not flat")};
                    if file.size!=r.data.len() as u64||sha256(r.data)!=file.sha {
                        return Err("zlib source member digest mismatch");
                    }
                    if selected.insert(leaf,r.data).is_some(){return Err("duplicate zlib source member")}
                }
            }
        }
    }
    if dirs!=39||files!=271||tar.len()-at!=1536||tar[at..].iter().any(|&b|b!=0) {
        return Err("zlib tar count or termination");
    }
    if selected.len()!=29||selected.len()!=tree.len(){return Err("missing reviewed zlib sources")}
    Ok(selected)
}
