#![feature(restricted_std, env_split_paths_ref)]
use std::{env, ffi::{OsStr, OsString}, fs, io::Write, path::{Path, PathBuf}, process::{self, Command}};

const SELF: &str = "/app/rust_std_build_env";
const TMP: &str = "/tmp/rust-build-env";
const PARTS: [&str; 6] = ["", "/app", "libs µ", "", "/tools/bin", ""];
const BYTES: &[u8] = b"cargo-like build output\x00\xff";

fn main() {
    assert_eq!(env::consts::OS, "dunit");
    if env::args().nth(1).as_deref() == Some("build-child") {
        assert_eq!(env::temp_dir(), Path::new(TMP));
        assert_eq!(env::home_dir().as_deref(), Some(Path::new(TMP)));
        let list = env::var_os("PATH").unwrap();
        let wanted = PARTS.map(Path::new);
        assert!(env::split_paths(&list).eq(wanted.iter().map(|p| p.to_path_buf())));
        assert!(env::split_paths_ref(&list).unwrap().eq(wanted));
        assert_eq!(env::join_paths(env::split_paths_ref(&list).unwrap()).unwrap(), list);
        let mut f = fs::File::create_new(env::temp_dir().join("build.out")).unwrap();
        f.write_all(BYTES).unwrap();
        return;
    }
    // This standalone fixture starts no threads and does not share environ with foreign code.
    unsafe { env::remove_var("TMPDIR"); env::remove_var("HOME"); }
    assert!(env::home_dir().is_none());
    unsafe { env::set_var("HOME", ""); }
    assert!(env::home_dir().is_none());
    assert_eq!(env::temp_dir(), Path::new("/tmp"));
    unsafe { env::set_var("TMPDIR", ""); }
    assert_eq!(env::temp_dir(), Path::new("/tmp"));
    assert_eq!(env::join_paths(std::iter::empty::<&str>()).unwrap(), OsString::new());
    assert_eq!(env::split_paths("").collect::<Vec<_>>(), [PathBuf::new()]);
    assert!(env::join_paths(["/ok", "/not:one"]).is_err());
    // A native libc environment can contain non-UTF-8 bytes. Dunit rejects
    // such bytes for file access, but its pure PATH list codec cannot lose them.
    unsafe extern "C" { fn setenv(k:*const core::ffi::c_char, v:*const core::ffi::c_char, force:i32)->i32; }
    assert_eq!(unsafe { setenv(c"DUNIT_RAW_PATH".as_ptr(), b"/raw\xff:/unit\x00".as_ptr().cast(), 1) }, 0);
    let raw = env::var_os("DUNIT_RAW_PATH").unwrap();
    let raw_parts: Vec<_> = env::split_paths_ref(&raw).unwrap().collect();
    assert_eq!(raw_parts[0].as_os_str().as_encoded_bytes(), b"/raw\xff");
    assert_eq!(env::join_paths(raw_parts).unwrap(), raw);
    let list = env::join_paths(PARTS).unwrap();
    assert_eq!(list, OsStr::new(":/app:libs µ::/tools/bin:"));
    fs::create_dir(TMP).unwrap();
    let child = Command::new(SELF).arg("build-child").env_clear()
        .env("TMPDIR", TMP).env("HOME", TMP).env("PATH", &list).output().unwrap();
    assert!(child.status.success(), "{:?}", child);
    let output = Path::new(TMP).join("build.out");
    assert_eq!(fs::read(&output).unwrap(), BYTES);
    fs::remove_file(output).unwrap();
    fs::remove_dir(TMP).unwrap();
    assert!(!Path::new(TMP).exists());
    println!("DUNIT_RUST_BUILD_ENV_PASS paths=6 tmpdir=child artifact=verified cleanup=ok");
    process::exit(51);
}
