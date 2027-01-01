//! Closed bzip2 source archive admission. Verify the compressed source pin
//! first, then bounded gzip and all tar structures, then the 11 reviewed files.
//! No archive-created paths, links, metadata or scripts are executed.
use super::{cap,copy_stage,d,digest,source_live,verify_file,Handle,Node,Result,Tree,File};
use alloc::collections::{BTreeMap,BTreeSet};
use dunit_tls_core::crypto::sha256;

const ARCHIVE:&str="/tmp/pbc-net-inbox/bzip2-source.tar.gz";
const SOURCE_PIN:&str="ab5a03176ee106d3f0fa90e381da478ddae405918153cca248e682cd0c4a2269";
const SOURCE_SIZE:usize=810029;
const TAR_SIZE:usize=3_143_680;
const PREFIX:&str="bzip2-1.0.8/";
const WITNESS_PIN:&str="52862e28b9a977a296462a2a89c2ead9c6ebbb64eac7e79555bdfb4278da5dd8";

fn octal(raw:&[u8])->Result<usize>{
    let text=core::str::from_utf8(raw).map_err(|_|"invalid tar number")?.trim_matches(|c|c==' '||c=='\0');
    if text.is_empty(){return Err("empty tar number")}
    let mut value=0usize;
    for b in text.bytes(){if !(b'0'..=b'7').contains(&b){return Err("invalid tar number")};
        value=value.checked_mul(8).and_then(|v|v.checked_add((b-b'0')as usize)).ok_or("tar number overflow")?;}
    Ok(value)
}
fn name(raw:&[u8])->Result<&str>{
    let end=raw.iter().position(|&b|b==0).ok_or("unterminated tar name")?;
    if raw[end..].iter().any(|&b|b!=0){return Err("tar name padding")}
    let text=core::str::from_utf8(&raw[..end]).map_err(|_|"invalid tar name")?;
    let leaf=text.strip_prefix(PREFIX).ok_or("tar prefix mismatch")?;
    if leaf.is_empty()||leaf.len()>64||matches!(leaf,"."|"..")||!leaf.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.')){
        return Err("unsafe tar leaf")
    }
    Ok(leaf)
}
fn select<'a>(tar:&'a[u8],tree:&Tree<'_>)->Result<BTreeMap<&'a str,&'a[u8]>> {
    if tar.len()!=TAR_SIZE||tar.len()%512!=0{return Err("tar extent mismatch")}
    let mut at=0usize;let mut all=BTreeSet::new();let mut selected=BTreeMap::new();
    loop{
        let header=tar.get(at..at+512).ok_or("truncated tar header")?;
        if header.iter().all(|&b|b==0){
            if all.len()!=56||tar.len()-at<1024||tar[at..].iter().any(|&b|b!=0){return Err("tar termination mismatch")}
            break
        }
        if all.len()>=56||header[156]!=b'0'||&header[257..265]!=b"ustar  \0"{return Err("unsupported tar record")}
        let expected=octal(&header[148..156])?;
        let checksum:usize=header.iter().enumerate().map(|(i,&b)|if (148..156).contains(&i){32}else{b as usize}).sum();
        if checksum!=expected{return Err("tar header checksum")}
        let leaf=name(&header[..100])?;
        if !all.insert(leaf){return Err("duplicate tar record")}
        let size=octal(&header[124..136])?;
        if size>2*1024*1024{return Err("tar member size limit")}
        let begin=at.checked_add(512).ok_or("tar extent overflow")?;
        let end=begin.checked_add(size).filter(|&n|n<=tar.len()).ok_or("truncated tar member")?;
        let aligned=end.checked_add(511).map(|v|v&!511).filter(|&n|n<=tar.len()).ok_or("tar padding extent")?;
        if tar[end..aligned].iter().any(|&b|b!=0){return Err("tar padding mismatch")}
        if let Some(node)=tree.get(leaf){
            let Node::File(file)=node else{return Err("invalid flat source inventory")};
            if file.size!=size as u64||sha256(&tar[begin..end])!=file.sha{return Err("source archive member digest mismatch")}
            selected.insert(leaf,&tar[begin..end]);
        }
        at=aligned;
    }
    if selected.len()!=tree.len()||selected.len()!=11{return Err("missing reviewed source files")}
    Ok(selected)
}
pub(super) enum Destination { Live, Installed }
pub(super) fn extract(tree:&Tree<'_>,witness_path:&str,destination:Destination)->Result<()> {
    let path=match destination {Destination::Live=>"/bzip2-src",Destination::Installed=>"/tmp/bzip2-src"};
    let compressed=source_live::read_pin(ARCHIVE,SOURCE_SIZE,&digest(SOURCE_PIN)?)?;
    if compressed.len()!=SOURCE_SIZE{return Err("source archive size mismatch")}
    let tar=dunit_http_core::inflate::inflate_gzip(&compressed,TAR_SIZE).map_err(|_|"source gzip verification failed")?;
    let selected=select(&tar,tree)?;
    let witness=source_live::read_pin(witness_path,8306,&digest(WITNESS_PIN)?)?;
    if witness.len()!=8306{return Err("source witness size mismatch")}
    // Every selected byte verified before the first fresh volatile directory.
    let r=d::mkdir(path);if r<0{return Err(d::error_name(r))}
    let root=Handle::new(cap::open(path,d::RIGHT_READ|d::RIGHT_WRITE))?;
    for (name,data) in selected {
        let out=copy_stage::create(&root,name,d::FILE_TYPE_FILE)?;
        copy_stage::write_all(&out,0,data)?;copy_stage::sync(&out)?;
        let Some(Node::File(file))=tree.get(name) else{return Err("source inventory changed")};verify_file(&out,file)?;
    }
    let out=copy_stage::create(&root,"native_witness.c",d::FILE_TYPE_FILE)?;
    copy_stage::write_all(&out,0,&witness)?;copy_stage::sync(&out)?;
    verify_file(&out,&File{size:8306,sha:digest(WITNESS_PIN)?})?;copy_stage::sync(&root)?;
    d::println("[PBC-SOURCE] independently pinned network source tar, exact 56 records and 11 reviewed members extracted");Ok(())
}
