#![feature(restricted_std)]
use std::{env,fs::{self,File,OpenOptions},io::{self,Read,Write,Seek},path::Path,process::{self,Command,Stdio}};
const SELF:&str="/app/rust_std_command_stdio";
const ROOT:&str="/tmp/rust-stdio";
const PAYLOAD:&[u8]=b"native file input\x00\xff";
const ERROR:&[u8]=b"native stderr\x00\xfe";
fn child(mode:&str)->!{
    match mode {
        "copy"=>{
            let mut data=Vec::new();io::stdin().read_to_end(&mut data).unwrap();
            assert_eq!(data,PAYLOAD);
            io::stdout().write_all(&data).unwrap();io::stdout().flush().unwrap();
            io::stderr().write_all(ERROR).unwrap();io::stderr().flush().unwrap();
        },
        "null"=>{
            assert_eq!(io::stdin().read(&mut[0u8;1]).unwrap(),0);
            let block=[0xa5;4096];
            for _ in 0..256 {io::stdout().write_all(&block).unwrap();io::stderr().write_all(&block).unwrap();}
            io::stdout().flush().unwrap();io::stderr().flush().unwrap();
        },
        _=>panic!("unexpected child"),
    }
    process::exit(0)
}
fn cmd(mode:&str)->Command{let mut c=Command::new(SELF);c.env_clear().arg(mode);c}
fn main(){
    if let Some(mode)=env::args().nth(1){child(&mode)}
    let root=Path::new(ROOT);fs::create_dir(root).unwrap();
    let input=root.join("input");let out=root.join("output");let err=root.join("error");
    fs::write(&input,PAYLOAD).unwrap();
    let mut source=File::open(&input).unwrap();
    let mut output=OpenOptions::new().write(true).create_new(true).open(&out).unwrap();
    let stderr=File::create_new(&err).unwrap();
    let s=cmd("copy").stdin(source.try_clone().unwrap()).stdout(output.try_clone().unwrap()).stderr(stderr).status().unwrap();
    assert!(s.success());assert_eq!(source.stream_position().unwrap(),PAYLOAD.len() as u64);
    assert_eq!(output.stream_position().unwrap(),PAYLOAD.len() as u64);
    assert_eq!(fs::read(&out).unwrap(),PAYLOAD);assert_eq!(fs::read(&err).unwrap(),ERROR);
    let s=cmd("copy").stdin(File::open(&input).unwrap()).stdout(output.try_clone().unwrap()).output().unwrap();
    assert!(s.status.success());assert!(s.stdout.is_empty());assert_eq!(s.stderr,ERROR);
    assert_eq!(fs::read(&out).unwrap(),[PAYLOAD,PAYLOAD].concat());
    assert_eq!(output.stream_position().unwrap(),2*PAYLOAD.len() as u64);
    let s=cmd("null").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).output().unwrap();
    assert!(s.status.success()&&s.stdout.is_empty()&&s.stderr.is_empty());
    for _ in 0..4{
        assert_eq!(Command::new("/app/absent-rust-stdio").env_clear().stdin(File::open(&input).unwrap()).stdout(output.try_clone().unwrap()).stderr(Stdio::null()).spawn().unwrap_err().kind(),io::ErrorKind::NotFound);
    }
    assert_eq!(fs::read(&out).unwrap(),[PAYLOAD,PAYLOAD].concat());
    drop((source,output));for p in [input,out,err]{fs::remove_file(p).unwrap()}fs::remove_dir(root).unwrap();
    println!("DUNIT_PUBLIC_RUST_STDIO_PASS file=three-streams shared-offset=ok capture=stderr null=2MiB failed-spawn=clean");
    process::exit(54)
}
