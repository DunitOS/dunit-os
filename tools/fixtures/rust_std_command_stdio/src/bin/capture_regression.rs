#![feature(restricted_std)]
use std::{io::{self,Read,Write},process::{self,Command,Stdio}};
const SELF:&str="/app/rust_std_capture";
const OUT:usize=196613;
const ERR:usize=180009;
const MAX_STREAM:usize=8*1024*1024;
fn pattern(i:usize,salt:u8)->u8{(i as u8).wrapping_mul(13).wrapping_add(salt)}
fn emit(w:&mut impl Write,n:usize,salt:u8){
    let mut at=0;let mut chunk=[0u8;4096];
    while at<n{
        let take=(n-at).min(chunk.len());
        for i in 0..take{chunk[i]=pattern(at+i,salt)}
        w.write_all(&chunk[..take]).unwrap();at+=take;
    }
    w.flush().unwrap();
}
fn verify(v:&[u8],n:usize,salt:u8){assert_eq!(v.len(),n);assert!(v.iter().enumerate().all(|(i,&b)|b==pattern(i,salt)));}
fn child(mode:&str)->!{
    match mode {
        "flood"=>{
            assert_eq!(io::stdin().read(&mut[0u8;1]).unwrap(),0);
            emit(&mut io::stdout(),OUT,7);emit(&mut io::stderr(),ERR,193);process::exit(53)
        },
        "single"=>{emit(&mut io::stdout(),OUT,43);process::exit(54)},
        "echo"=>{
            let mut input=Vec::new();io::stdin().read_to_end(&mut input).unwrap();
            io::stdout().write_all(&input).unwrap();io::stdout().flush().unwrap();process::exit(55)
        },
        "overflow"=>{
            emit(&mut io::stdout(),MAX_STREAM+1,19);emit(&mut io::stderr(),ERR,31);process::exit(56)
        },
        _=>{println!("DUNIT_UNEXPECTED_CAPTURE_CHILD");process::exit(99)}
    }
}
fn cmd(mode:&str)->Command{let mut c=Command::new(SELF);c.arg(mode).env_clear();c}
fn main(){
    let args:Vec<_>=std::env::args().collect();
    if args.len()>1{child(&args[1])}
    let o=cmd("flood").output().unwrap();assert_eq!(o.status.code(),Some(53));verify(&o.stdout,OUT,7);verify(&o.stderr,ERR,193);
    let p=cmd("flood").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let o=p.wait_with_output().unwrap();assert_eq!(o.status.code(),Some(53));verify(&o.stdout,OUT,7);verify(&o.stderr,ERR,193);
    let o=cmd("single").stdout(Stdio::piped()).spawn().unwrap().wait_with_output().unwrap();
    assert_eq!(o.status.code(),Some(54));verify(&o.stdout,OUT,43);assert!(o.stderr.is_empty());
    let payload=b"native stdin\0echo\xff";
    let mut p=cmd("echo").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input=p.stdin.take().unwrap();input.write_all(payload).unwrap();drop(input);
    let o=p.wait_with_output().unwrap();assert_eq!(o.status.code(),Some(55));assert_eq!(o.stdout,payload);
    let (reader,mut writer)=io::pipe().unwrap();
    let p=cmd("echo").stdin(reader).stdout(Stdio::piped()).spawn().unwrap();
    writer.write_all(payload).unwrap();drop(writer);
    let o=p.wait_with_output().unwrap();assert_eq!(o.status.code(),Some(55));assert_eq!(o.stdout,payload);
    let (mut reader,mut writer)=io::pipe().unwrap();let mut clone=reader.try_clone().unwrap();
    writer.write_all(b"abc").unwrap();drop(writer);
    let mut a=[0u8;1];clone.read_exact(&mut a).unwrap();assert_eq!(&a,b"a");drop(clone);
    let mut rest=Vec::new();reader.read_to_end(&mut rest).unwrap();assert_eq!(rest,b"bc");
    let e=cmd("overflow").output().unwrap_err();assert_eq!(e.kind(),io::ErrorKind::FileTooLarge);
    for _ in 0..4{
        assert_eq!(cmd("never").current_dir("/tmp/absent-stage10").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap_err().kind(),io::ErrorKind::NotFound);
        assert_eq!(Command::new("/app/absent-stage10").env_clear().stdout(Stdio::piped()).spawn().unwrap_err().kind(),io::ErrorKind::NotFound);
    }
    assert_eq!(cmd("never").stdout(Stdio::from(io::stdout())).spawn().unwrap_err().kind(),io::ErrorKind::Unsupported);
    assert_eq!(Command::new("rust_std_capture").env_clear().stdout(Stdio::piped()).spawn().unwrap_err().kind(),io::ErrorKind::NotFound);
    println!("DUNIT_PUBLIC_RUST_CAPTURE_PASS two_streams=196613+180009 eof=ok pipe_clone=ok overflow=reaped");
    process::exit(50);
}
