#![feature(restricted_std)]
fn main() {
    let cwd = std::env::current_dir().unwrap();
    let mut args = std::env::args();
    let arg0 = args.next().unwrap();
    assert_eq!(args.next().as_deref(), Some("probe arg"));
    assert!(args.next().is_none());
    println!("TOOL B|{arg0}|{}|{}", cwd.display(), std::env::var("PATH").unwrap_or_default());
}
