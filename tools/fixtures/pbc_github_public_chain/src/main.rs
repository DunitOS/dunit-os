//! Offline official CA and public CT issuance witness, never a TLS handshake
//! or production trust-policy selection.
use dunit_cert_store::{StoreError, TrustBundle};
use dunit_tls_core::{Certificate,TlsError,crypto::sha256,x509::{verify_chain,SigAlg}};
use std::{env,fs,path::Path};
#[path="../pins.rs"]
mod pins;
use pins::{INPUTS,ROOT_PIN};
fn hex(raw:&[u8])->String{raw.iter().map(|b|format!("{b:02x}")).collect()}
fn main(){
    let args:Vec<_>=env::args().collect();
    assert!(args.len()==2||args.len()==3,"usage: witness DIRECTORY [new-review-only-dcrt]");
    let mut der=Vec::new();let mut certs=Vec::new();
    for (name,pin) in INPUTS{
        let file=Path::new(&args[1]).join(name);
        assert!(file.is_file()&&!file.is_symlink()&&file.metadata().unwrap().len()<16*1024);
        let b=fs::read(file).unwrap();assert_eq!(hex(&sha256(&b)),pin);
        let cert=Certificate::parse(&b).expect(name);
        if name!="github-leaf.der" && name!="wildcard-29813086713.der"{assert!(cert.is_ca&&cert.key_cert_sign==Some(true));}
        certs.push(cert);der.push(b);
    }
    for (child,parent) in [(0,0),(1,0),(2,1),(3,3),(4,3),(5,4),(6,6),(7,6),(8,5)]{
        certs[child].verify_signed_by(&certs[parent]).expect("public signature");
        let mut bad=certs[child].clone();*bad.sig_value.last_mut().unwrap()^=1;
        assert_eq!(bad.verify_signed_by(&certs[parent]),Err(TlsError::BadSignature));
        println!("{} <- {} verified; signature mutation rejected",INPUTS[child].0,INPUTS[parent].0);
    }
    assert_eq!(certs[0].sig_alg,SigAlg::RsaSha384);
    assert_eq!(certs[1].sig_alg,SigAlg::RsaSha384);
    assert_eq!(certs[2].sig_alg,SigAlg::RsaSha256);
    // Candidate two-root blob for review only. R46 corresponds to the
    // observed GitHub issuance. X1 is the older wildcard issuer family's
    // compatibility root; no current second-hop endpoint is proven.
    let bundle=TrustBundle::from_ders(1,1,vec![der[0].clone(),der[3].clone()]).unwrap();
    let blob=bundle.encode();assert_eq!(hex(&sha256(&blob)),ROOT_PIN);let decoded=TrustBundle::decode_verified(&blob).unwrap();
    assert_eq!(decoded.encode(),blob);
    let mut corrupt=blob.clone();corrupt[28]^=1;
    assert!(matches!(TrustBundle::decode_verified(&corrupt),Err(StoreError::ChecksumMismatch)));
    assert!(TrustBundle::decode_verified(&blob[..blob.len()-1]).is_err());
    let chain=vec![der[2].clone(),der[1].clone()];
    let now=1_798_848_000; // 2027-01-02T00:00:00Z
    assert!(certs[2].not_before<=now&&now<=certs[2].not_after);
    let leaf=verify_chain(&chain,decoded.anchors(),"github.com",now).unwrap();
    assert_eq!(leaf.public_key,certs[2].public_key);
    assert!(matches!(verify_chain(&chain,decoded.anchors(),"release-assets.githubusercontent.com",now),Err(TlsError::InvalidCertificate)));
    assert!(matches!(verify_chain(&chain,decoded.anchors(),"github.com",certs[2].not_after+1),Err(TlsError::CertificateExpired)));
    assert!(matches!(verify_chain(&chain,&[certs[3].clone()],"github.com",now),Err(TlsError::UntrustedRoot)));
    let mut bad=chain.clone();*bad[1].last_mut().unwrap()^=1;
    assert!(matches!(verify_chain(&bad,decoded.anchors(),"github.com",now),Err(TlsError::BadSignature)));
    let historical=vec![der[8].clone(),der[5].clone(),der[4].clone()];
    assert!(matches!(verify_chain(&historical,decoded.anchors(),"release-assets.githubusercontent.com",now),Err(TlsError::CertificateExpired)));
    let past=certs[8].not_before+86400;
    let leaf=verify_chain(&historical,decoded.anchors(),"release-assets.githubusercontent.com",past).unwrap();
    assert_eq!(leaf.public_key,certs[8].public_key);
    assert!(matches!(verify_chain(&historical,decoded.anchors(),"github.com",past),Err(TlsError::InvalidCertificate)));
    println!("Historical wildcard issuance chain verified ONLY inside its validity window; expired at 2027-01-02");
    println!("Actual CT github.com certificate chain verified at recorded time; wrong host/expiry/unrelated anchor/corrupt intermediate rejected");
    println!("DCRT review only: {} bytes, SHA256 {}",blob.len(),hex(&sha256(&blob)));
    if args.len()==3{
        use std::io::Write;
        fs::OpenOptions::new().create_new(true).write(true).open(&args[2]).unwrap().write_all(&blob).unwrap();
    }
    println!("No live endpoint claim, no production trust selection.");
}
