//! Host-only compatibility witness for one candidate public root. This is
//! intentionally not a production trust bundle or public endpoint qualification.
use dunit_cert_store::{parse_pem_certs,StoreError,TrustBundle};
use dunit_tls_core::{Certificate,TlsError,crypto::sha256,x509::{PublicKey,SigAlg,verify_chain}};
use std::{env,fs};

// Official ISRG CP/CPS v6.1 §1.1 fingerprints (not the developer TLS proxy).
const X1:&str="96bcec06264976f37460779acf28c5a7cfe8a3c0aae11a8ffcee05c0bddf08c6";
const X2:&str="69729b8e15a86efc177a57afb7171dfc64add28c2fca8cf1507e34453ccb1470";
fn hex(bytes:&[u8])->String{bytes.iter().map(|b|format!("{b:02x}")).collect()}
fn read_exact_pem(path:&str,pin:&str)->Vec<u8>{
    let raw=fs::read(path).expect("public PEM input");assert!(raw.len()<=16*1024);
    let ders=parse_pem_certs(std::str::from_utf8(&raw).unwrap()).unwrap();assert_eq!(ders.len(),1);
    let der=ders.into_iter().next().unwrap();assert_eq!(hex(&sha256(&der)),pin);der
}
fn main(){
    let args:Vec<_>=env::args().collect();assert_eq!(args.len(),3,"usage: witness ISRG_ROOT_X1.pem ISRG_ROOT_X2.pem");
    let x1=read_exact_pem(&args[1],X1);let x2=read_exact_pem(&args[2],X2);
    let cert=Certificate::parse(&x1).expect("X1 parser");
    assert!(cert.is_ca&&cert.key_cert_sign==Some(true));
    assert_eq!(cert.issuer_der,cert.subject_der);assert_eq!(cert.sig_alg,SigAlg::RsaSha256);
    match &cert.public_key{PublicKey::Rsa{n,e}=>{assert_eq!(n.len(),512);assert_ne!(n[0]&0x80,0);assert_eq!(e,&[1,0,1]);},_=>panic!("X1 key kind")}
    assert_eq!(cert.not_before,1433415878);assert_eq!(cert.not_after,2064567878);
    cert.verify_signed_by(&cert).expect("X1 self signature");
    assert!(!cert.matches_host("sourceware.org"));
    assert!(matches!(verify_chain(&[x1.clone()],&[cert.clone()],"sourceware.org",1_798_900_000),Err(TlsError::InvalidCertificate)));
    assert!(matches!(verify_chain(&[x1.clone()],&[cert.clone()],"sourceware.org",cert.not_after+1),Err(TlsError::CertificateExpired)));
    let bundle=TrustBundle::from_ders(1,1,vec![x1.clone()]).unwrap();let blob=bundle.encode();
    let decoded=TrustBundle::decode_verified(&blob).unwrap();assert_eq!(decoded.encode(),blob);assert_eq!(decoded.anchors().len(),1);
    assert_eq!(decoded.anchors()[0].public_key,cert.public_key);
    let mut broken=blob.clone();broken[28]^=1;assert!(matches!(TrustBundle::decode_verified(&broken),Err(StoreError::ChecksumMismatch)));
    let mut signature=x1.clone();*signature.last_mut().unwrap()^=1;let altered=Certificate::parse(&signature).expect("signature-only mutation structurally valid");
    assert!(matches!(altered.verify_signed_by(&cert),Err(TlsError::BadSignature)));assert_ne!(hex(&sha256(&signature)),X1);
    // A DCRT checksum is not publisher authentication; exact root identity
    // is checked independently. The unsupported X2 must not silently enter.
    assert!(matches!(Certificate::parse(&x2),Err(TlsError::UnsupportedAlgorithm)));
    assert!(matches!(TrustBundle::from_ders(1,1,vec![x2]),Err(StoreError::InvalidCert)));
    println!("candidate X1 exact DER {} bytes RSA4096/SHA256 self signature PASS; validity {}..{}",x1.len(),cert.not_before,cert.not_after);
    println!("DCRT exact roundtrip {} bytes SHA256 {}; tamper, invalid server name, expiry, altered signature and unsupported X2 rejected",blob.len(),hex(&sha256(&blob)));
    println!("No production trust or public endpoint/chain qualification.");
}
