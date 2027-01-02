//! Verify compressed and expanded pins, then materialize only the 29
//! reviewed source files into the fresh volatile test directory.
use super::{cap,copy_stage,d,digest,source_live,verify_file,Handle,Node,Result,Tree,zlib_tar};
use dunit_tls_core::crypto::sha256;
const ARCHIVE:&str="/tmp/pbc-net-inbox/zlib-source.tar.gz";
const COMPRESSED_PIN:&str="b19d5724a253e50dee58620937ed1ca4e1fa2e6305baa18375afd56f2a2b9355";
const RAW_PIN:&str="ebd8c9792a14ce06a0914990bdcfc8b59949653904fa35676a81f5ae7b63000f";
const SIZE:usize=1_569_180;
#[derive(Clone,Copy)]
pub(super) enum Destination{Live,Installed}
pub(super) fn extract(tree:&Tree<'_>,destination:Destination)->Result<()> {
    let path=match destination{Destination::Live=>"/zlib-src",Destination::Installed=>"/tmp/zlib-src"};
    let gzip=source_live::read_pin(ARCHIVE,SIZE,&digest(COMPRESSED_PIN)?)?;
    if gzip.len()!=SIZE{return Err("zlib source compressed extent")}
    let tar=dunit_http_core::inflate::inflate_gzip(&gzip,zlib_tar::TAR_SIZE).map_err(|_|"zlib source gzip verification failed")?;
    if tar.len()!=zlib_tar::TAR_SIZE||sha256(&tar)!=digest(RAW_PIN)?{return Err("zlib source raw tar pin mismatch")}
    let chosen=zlib_tar::select(&tar,tree)?;
    let raw=d::mkdir(path);if raw<0{return Err(d::error_name(raw))}
    let root=Handle::new(cap::open(path,d::RIGHT_READ|d::RIGHT_WRITE))?;
    for (name,data) in chosen {
        let output=copy_stage::create(&root,name,d::FILE_TYPE_FILE)?;
        copy_stage::write_all(&output,0,data)?;
        copy_stage::sync(&output)?;
        let Some(Node::File(file))=tree.get(name) else{return Err("zlib source review changed")};
        verify_file(&output,file)?;
    }
    copy_stage::sync(&root)?;
    d::println("[PBC-ZLIB] pinned gzip and 311 tar records verified, exact 29 sources extracted");
    Ok(())
}
