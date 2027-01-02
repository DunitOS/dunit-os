//! Offline official CA signature and parser witness, not public endpoint
//! qualification. No production trust anchors are emitted.
use dunit_tls_core::{Certificate,crypto::sha256,x509::{PublicKey,SigAlg,verify_signature},TlsError};
use dunit_cert_store::TrustBundle;
use std::{env,fs,path::Path};

const INPUTS:[(&str,&str);11]=[
    ("isrgrootx1.der","96bcec06264976f37460779acf28c5a7cfe8a3c0aae11a8ffcee05c0bddf08c6"),
    ("isrg-root-x2.der","69729b8e15a86efc177a57afb7171dfc64add28c2fca8cf1507e34453ccb1470"),
    ("root-x2-by-x1.der","ee5f7abd6981bb0255632cd8f49283451b4b18844d12040b44ee00f07b8fe2c6"),
    ("root-ye.der","e14ffcad5b0025731006caa43a121a22d8e9700f4fb9cf852f02a708aa5d5666"),
    ("root-ye-by-x2.der","0fc0901cca2bae9e9fdbb02d50d02f1094f7b36672086991b9e897626dc485f0"),
    ("int-ye1.der","a2372d06431e9716365eeed47ec020351497d182fcc038e457e58168a03cac07"),
    ("int-ye2.der","97658de8c68dfa98ace1e5028a63d54a1aae911b3e21471076c6850cd08cbab4"),
    ("int-ye3.der","82bcfc482cc19f71e6f98f4a027616ebda6d47096d408b336160d1c0ef8b995a"),
    ("root-yr-by-x1.der","072639d0b140d5bffae16ad9c3f6cc6086040621f51ee61a6d46a8915c07cf76"),
    ("int-yr1.der","13949634d99cd6fd6aa80bc034fefacceb1969feef986586713ecdbb05758d3f"),
    ("int-yr2.der","238b85a0099c65b970477d5724f1a1d475ce5058cffe4efa8733899bdb863c47"),
];
fn hex(raw:&[u8])->String{raw.iter().map(|b|format!("{b:02x}")).collect()}
fn main(){
    let args:Vec<_>=env::args().collect();assert_eq!(args.len(),2,"usage: witness DIRECTORY");
    let keys=Path::new(&args[1]);let mut data=Vec::new();let mut certs=Vec::new();
    for (file,pin) in INPUTS{
        let path=keys.join(file);assert!(path.is_file()&&!path.is_symlink()&&path.metadata().unwrap().len()<16*1024);
        let raw=fs::read(path).unwrap();assert_eq!(hex(&sha256(&raw)),pin);
        let cert=Certificate::parse(&raw).expect(file);
        assert!(cert.is_ca&&cert.key_cert_sign==Some(true));
        data.push(raw);certs.push(cert);
    }
    for (leaf,issuer) in [(0,0),(1,1),(2,0),(3,3),(4,1),(4,2),(5,4),(6,4),(7,4),(8,0),(9,8),(10,8)] {
        let cur=&certs[leaf];let parent=&certs[issuer];
        cur.verify_signed_by(parent).expect("exact official CA signature");
        let mut bad=cur.clone();*bad.sig_value.last_mut().unwrap()^=1;
        assert_eq!(bad.verify_signed_by(parent),Err(TlsError::BadSignature));
        println!("{} <- {} verified; signature mutation rejected",INPUTS[leaf].0,INPUTS[issuer].0);
    }
    for (a,b) in [(1,2),(3,4)] {
        assert_eq!(certs[a].subject_der,certs[b].subject_der);
        assert_eq!(certs[a].public_key,certs[b].public_key);
    }
    for i in [1,3,4,5,6,7] {
        assert_eq!(certs[i].sig_alg,SigAlg::EcdsaP384Sha384);
    }
    for i in 1..8 {
        let PublicKey::EcdsaP384(point)=&certs[i].public_key else{panic!("expected P384")};
        let off=data[i].windows(point.len()).position(|v|v==point).unwrap();
        let mut bad=data[i].clone();bad[off+1..off+97].fill(0);
        assert!(matches!(Certificate::parse(&bad),Err(TlsError::InvalidCertificate)));
    }
    assert_eq!(verify_signature(&certs[0].public_key,&SigAlg::EcdsaP384Sha384,
        &certs[5].raw_tbs,&certs[5].sig_value),Err(TlsError::BadSignature));
    // Exercise DCRT support only in memory. Do not select or emit a store.
    let bundle=TrustBundle::from_ders(1,1,vec![data[1].clone()]).unwrap();let blob=bundle.encode();
    assert_eq!(TrustBundle::decode_verified(&blob).unwrap().encode(),blob);
    println!("Exact X1/X2/YE/YR signature paths, malformed P384 SEC1, cross-key algorithm and DCRT readback PASS. No trust store emitted.");
}
