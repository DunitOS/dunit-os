#![feature(restricted_std)]
use std::{env, fs, io, path::{Path, PathBuf}, process::{self, Command}};

const ROOT: &str = "/tmp/rust-build-dir";
const SELF: &str = "/app/rust_std_directory";

fn child() {
    // A genuine absolute-path build helper writes two similarly named outputs,
    // a Unicode output, and a directory. No native compiler is claimed.
    let root = env::temp_dir();
    fs::write(root.join("x".repeat(63)), b"short").unwrap();
    fs::write(root.join("x".repeat(64)), b"long").unwrap();
    fs::write(root.join("é".repeat(32)), b"unicode").unwrap();
    fs::create_dir(root.join("sub")).unwrap();
}

fn main() {
    if env::args().nth(1).as_deref() == Some("build") {
        child();
        return;
    }
    let initial = env::current_dir().unwrap();
    let root = Path::new(ROOT);
    fs::create_dir(root).unwrap();
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    let status = Command::new(SELF).arg("build").env_clear().env("TMPDIR", root).status().unwrap();
    assert!(status.success());
    env::set_current_dir("/tmp").unwrap();
    let mut entries = fs::read_dir("rust-build-dir").unwrap().collect::<io::Result<Vec<_>>>().unwrap();
    entries.sort_by_key(|e| e.file_name());
    // The metadata path remains relative to the original cwd, not the current
    // process directory; DirEntry::path keeps the caller's relative spelling.
    env::set_current_dir(&initial).unwrap();
    let expected = ["sub".to_owned(), "x".repeat(63), "x".repeat(64), "é".repeat(32)];
    assert_eq!(entries.len(), expected.len());
    for (i, (entry, name)) in entries.iter().zip(&expected).enumerate() {
        assert_eq!(entry.file_name(), name.as_str());
        assert_eq!(entry.path(), PathBuf::from("rust-build-dir").join(name));
        let ty = entry.file_type().unwrap();
        assert_eq!(ty.is_dir(), i == 0);
        let meta = entry.metadata().unwrap();
        assert_eq!(meta.is_dir(), i == 0);
        if i != 0 {
            assert_eq!(meta.len(), [0,5,4,7][i]);
        }
    }
    let overlong = root.join("z".repeat(65));
    fs::write(&overlong, b"still a valid file").unwrap();
    assert_eq!(fs::read_dir(root).unwrap_err().raw_os_error(), Some(27)); // EFBIG
    fs::remove_file(overlong).unwrap();
    assert_eq!(fs::read_dir(root.join(&expected[1])).unwrap_err().kind(), io::ErrorKind::NotADirectory);
    assert_eq!(fs::read_dir(root.join("absent")).unwrap_err().kind(), io::ErrorKind::NotFound);
    assert_eq!(fs::read_dir("").unwrap_err().kind(), io::ErrorKind::InvalidInput);
    for (i, name) in expected.iter().enumerate() {
        if i == 0 {
            fs::remove_dir(root.join(name)).unwrap();
        } else {
            fs::remove_file(root.join(name)).unwrap();
        }
    }
    fs::remove_dir(root).unwrap();
    assert!(!root.exists());
    println!("DUNIT_PUBLIC_RUST_DIR_PASS build_child=ok exact=63+64+utf8-64 kinds=ok cwd=stable overflow=EFBIG cleanup=ok");
    process::exit(52);
}
