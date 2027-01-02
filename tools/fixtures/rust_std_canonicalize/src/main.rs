#![feature(restricted_std, dirfd)]
use std::{env,fs,io,path::{Path,PathBuf},process::{self,Command}};
const ROOT:&str="/tmp/rust-canonical";
const SELF:&str="/app/rust_std_canonicalize";

fn child() {
    let dir=env::temp_dir();
    fs::create_dir(dir.join("inputs")).unwrap();
    fs::write(dir.join("inputs/source.rs"),b"fn main() {}\n").unwrap();
    println!("{}",fs::canonicalize(dir.join("./inputs//source.rs")).unwrap().display());
}
fn main(){
    if env::args().nth(1).as_deref()==Some("child"){child();return}
    let saved=env::current_dir().unwrap();
    let dir=Path::new(ROOT);fs::create_dir(dir).unwrap();
    let output=Command::new(SELF).arg("child").env_clear().env("TMPDIR",dir).output().unwrap();
    assert!(output.status.success());assert!(output.stderr.is_empty());
    assert_eq!(output.stdout,format!("{ROOT}/inputs/source.rs\n").as_bytes());
    env::set_current_dir(dir).unwrap();
    let p=fs::canonicalize("./inputs//../inputs/source.rs").unwrap();
    assert_eq!(p,dir.join("inputs/source.rs"));
    assert_eq!(fs::read(&p).unwrap(),b"fn main() {}\n");
    assert_eq!(fs::canonicalize("../../../../../").unwrap(),PathBuf::from("/"));
    assert_eq!(fs::canonicalize("missing/../inputs").unwrap_err().kind(),io::ErrorKind::NotFound);
    assert_eq!(fs::canonicalize("inputs/source.rs/").unwrap_err().kind(),io::ErrorKind::NotADirectory);
    assert_eq!(fs::canonicalize("inputs/source.rs/../inputs").unwrap_err().kind(),io::ErrorKind::NotADirectory);
    assert_eq!(fs::canonicalize("").unwrap_err().kind(),io::ErrorKind::NotFound);
    assert_eq!(fs::canonicalize("x".repeat(257)).unwrap_err().raw_os_error(),Some(36));
    // Do not accidentally enable the path-only common Dir fallback.
    assert_eq!(fs::Dir::open(dir).unwrap_err().kind(),io::ErrorKind::Unsupported);
    assert_eq!(fs::read_dir(dir).unwrap().dir().unwrap_err().kind(),io::ErrorKind::Unsupported);
    env::set_current_dir(&saved).unwrap();
    fs::remove_file(p).unwrap();fs::remove_dir(dir.join("inputs")).unwrap();fs::remove_dir(dir).unwrap();
    println!("DUNIT_PUBLIC_RUST_CANONICAL_PASS child=actual source=verified cwd=relative missing=ENOENT non-dir=ENOTDIR bound=256 dirfd=unsupported");
    process::exit(55)
}
