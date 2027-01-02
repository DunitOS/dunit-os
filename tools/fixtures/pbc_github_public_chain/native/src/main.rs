//! Diskless witness only; no capability grant, network, install or trust change.
#![no_std]
#![no_main]
extern crate alloc;
use alloc::{format,vec,vec::Vec};
use dunit::{cert,errno,fs,Error,Result};
use dunit_tls_core::{crypto::sha256,x509::verify_chain,TlsError};

const PREFIX:&str="/assets/pbc-ca-audit";
#[path="../../pins.rs"]
mod pins;
use pins::{INPUTS,ROOT_PIN};
fn hex(raw:&[u8])->alloc::string::String{raw.iter().map(|b|format!("{b:02x}")).collect()}
fn read(name:&str)->Result<Vec<u8>>{
    let data=fs::read_bounded(&format!("{PREFIX}/{name}"),16*1024)?;
    if let Some((_,pin))=INPUTS.iter().find(|(file,_)|*file==name){
        if hex(&sha256(&data))!=*pin{return Err(Error(errno::EIO));}
    }
    Ok(data)
}
#[dunit::main]
fn main()->Result<()>{
    let blob=read("candidate-review.dcrt")?;
    let pin=hex(&sha256(&blob));
    if pin!=ROOT_PIN{return Err(Error(errno::EIO));}
    let roots=cert::load_store_blob(&format!("{PREFIX}/candidate-review.dcrt"))?;
    if roots.active_blob()!=blob||roots.anchors().len()!=2{return Err(Error(errno::EIO));}
    if !matches!(cert::load_store_blob(&format!("{PREFIX}/corrupt-review.dcrt")),Err(Error(errno::EINVAL))){
        return Err(Error(errno::EIO));
    }
    dunit::println!("[PBC-CA-AUDIT] exact native DCRT bytes and checksum rejection verified")?;
    let now=1_798_848_000;
    let chain=vec![read("github-leaf.der")?,read("R36.der")?];
    if verify_chain(&chain,roots.anchors(),"github.com",now).is_err()
        || !matches!(verify_chain(&chain,roots.anchors(),"release-assets.githubusercontent.com",now),Err(TlsError::InvalidCertificate)){
        return Err(Error(errno::EIO));
    }
    let mut corrupted=chain.clone();let last=corrupted[1].last_mut().ok_or(Error(errno::EINVAL))?;*last^=1;
    if !matches!(verify_chain(&corrupted,roots.anchors(),"github.com",now),Err(TlsError::BadSignature)){
        return Err(Error(errno::EIO));
    }
    let historical=vec![read("wildcard-29813086713.der")?,read("YR1.der")?,read("YR.der")?];
    let historical_time=1_789_430_000; // inside 2026-09-13..2026-12-12
    if verify_chain(&historical,roots.anchors(),"release-assets.githubusercontent.com",historical_time).is_err()
        || !matches!(verify_chain(&historical,roots.anchors(),"release-assets.githubusercontent.com",now),Err(TlsError::CertificateExpired)){
        return Err(Error(errno::EIO));
    }
    dunit::println!("[PBC-CA-AUDIT] CT chain, wrong host, bad signature, historical validity and expiry verified; offline only")
}
