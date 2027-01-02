#![feature(restricted_std)]
use std::{env,fs,io::{self,Write},path::Path,process::{self,Command,Stdio},thread,time::{Duration,Instant}};
const SELF:&str="/app/rust_std_command";
const DIR:&str="/tmp/rust-command-stage9";
fn child(mode:&str,args:&[String])->!{
    match mode{
        "child"=>{
            assert_eq!(env::current_dir().unwrap(),Path::new(DIR));
            assert_eq!(env::var("DUNIT_CMD_CHILD").unwrap(),"child");
            assert!(env::var_os("DUNIT_CMD_PARENT").is_none());
            assert_eq!(env::vars_os().count(),1);
            let mut f=fs::OpenOptions::new().write(true).create_new(true).open("child.txt").unwrap();
            f.write_all(b"actual child cwd").unwrap();drop(f);
            let t=Instant::now();
            while !Path::new("release").exists(){
                assert!(t.elapsed()<Duration::from_secs(10));thread::sleep(Duration::from_millis(1));
            }
            process::exit(37)
        },
        "inherit"=>{
            assert_eq!(env::var("DUNIT_CMD_KEEP").unwrap(),"kept");
            assert_eq!(env::var("DUNIT_CMD_OVERRIDE").unwrap(),"new");
            assert!(env::var_os("DUNIT_CMD_REMOVE").is_none());process::exit(0)
        },
        "empty"=>{assert_eq!(env::vars_os().count(),0);process::exit(0)},
        "bounds"=>{
            assert_eq!(args.len(),16);assert_eq!(args[15].len(),128);
            let vars:Vec<_>=env::vars().collect();
            assert_eq!(vars.len(),16);assert!(vars.iter().all(|(k,v)|k.len()==3&&v.len()==124));
            process::exit(0)
        },
        _=>{println!("DUNIT_UNEXPECTED_CHILD");process::exit(99)}
    }
}
fn cmd(mode:&str)->Command{let mut c=Command::new(SELF);c.arg(mode);c}
fn main(){
    let args:Vec<_>=env::args().collect();
    if args.len()>1{child(&args[1],&args)}
    let parent=process::id();assert!(parent>0);
    let saved=env::current_dir().unwrap();let dir=Path::new(DIR);
    fs::create_dir(dir).unwrap();unsafe{env::set_var("DUNIT_CMD_PARENT","parent")};
    let mut c=cmd("child");c.env_clear().env("DUNIT_CMD_CHILD","child").current_dir(dir);
    let mut p=c.spawn().unwrap();assert!(p.id()>0&&p.id()!=parent);
    assert!(p.stdin.is_none()&&p.stdout.is_none()&&p.stderr.is_none());
    assert!(p.try_wait().unwrap().is_none());
    assert_eq!(p.kill().unwrap_err().kind(),io::ErrorKind::Unsupported);
    fs::write(dir.join("release"),b"go").unwrap();
    let s=p.wait().unwrap();assert_eq!(s.code(),Some(37));assert!(!s.success());
    assert_eq!(p.wait().unwrap(),s);assert_eq!(p.try_wait().unwrap(),Some(s));
    assert_eq!(fs::read(dir.join("child.txt")).unwrap(),b"actual child cwd");
    assert_eq!(env::current_dir().unwrap(),saved);assert_eq!(env::var("DUNIT_CMD_PARENT").unwrap(),"parent");
    assert!(env::vars_os().count()<=13);
    unsafe{env::set_var("DUNIT_CMD_KEEP","kept");env::set_var("DUNIT_CMD_OVERRIDE","old");env::set_var("DUNIT_CMD_REMOVE","remove")};
    assert!(cmd("inherit").env("DUNIT_CMD_OVERRIDE","new").env_remove("DUNIT_CMD_REMOVE").status().unwrap().success());
    assert_eq!(env::var("DUNIT_CMD_OVERRIDE").unwrap(),"old");
    assert_eq!(env::var("DUNIT_CMD_REMOVE").unwrap(),"remove");
    assert!(cmd("empty").env_clear().status().unwrap().success());
    let mut bound=cmd("bounds");bound.env_clear();
    for _ in 0..13{bound.arg("x");}bound.arg("x".repeat(128));
    for i in 0..16{bound.env(format!("K{i:02}"),"x".repeat(124));}
    assert!(bound.status().unwrap().success());
    assert_eq!(cmd("never").args((0..15).map(|_|"x")).spawn().unwrap_err().kind(),io::ErrorKind::ArgumentListTooLong);
    assert_eq!(cmd("never").arg("x".repeat(129)).spawn().unwrap_err().kind(),io::ErrorKind::ArgumentListTooLong);
    assert_eq!(cmd("never").env_clear().env("K","x".repeat(127)).spawn().unwrap_err().kind(),io::ErrorKind::ArgumentListTooLong);
    assert_eq!(cmd("never").env("bad=name","v").spawn().unwrap_err().kind(),io::ErrorKind::InvalidInput);
    assert_eq!(cmd("never").arg("nul\0arg").spawn().unwrap_err().kind(),io::ErrorKind::InvalidInput);
    assert_eq!(cmd("never").current_dir(dir.join("absent")).spawn().unwrap_err().kind(),io::ErrorKind::NotFound);
    assert_eq!(Command::new("/app/absent-stage9").arg("never").spawn().unwrap_err().kind(),io::ErrorKind::NotFound);
    assert_eq!(Command::new("rust_std_command").env_clear().arg("never").spawn().unwrap_err().kind(),io::ErrorKind::NotFound);
    assert_eq!(cmd("never").stdout(Stdio::null()).spawn().unwrap_err().kind(),io::ErrorKind::Unsupported);
    assert_eq!(cmd("never").stdout(Stdio::from(fs::File::open(dir.join("child.txt")).unwrap())).spawn().unwrap_err().kind(),io::ErrorKind::Unsupported);
    for k in ["DUNIT_CMD_PARENT","DUNIT_CMD_KEEP","DUNIT_CMD_OVERRIDE","DUNIT_CMD_REMOVE"]{unsafe{env::remove_var(k)}}
    fs::remove_file(dir.join("child.txt")).unwrap();fs::remove_file(dir.join("release")).unwrap();fs::remove_dir(dir).unwrap();
    assert_eq!(env::current_dir().unwrap(),saved);
    println!("DUNIT_PUBLIC_RUST_COMMAND_PASS child=37 cache=ok cwd=isolated inherit=ok empty=0 bounds=16x128 refuse=ok");
    process::exit(49);
}
