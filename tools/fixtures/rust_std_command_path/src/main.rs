#![feature(restricted_std)]
use std::{env, fs, io, path::Path, process::Command};

const BASE: &str = "/tmp/rust-path";

fn child(program: &str) -> Command {
    let mut command = Command::new(program);
    command.arg("probe arg");
    command
}

fn verify(command: &mut Command, tool: char, arg0: &str, cwd: &Path, pathlist: &str) {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    assert_eq!(output.stdout, format!("TOOL {tool}|{arg0}|{}|{pathlist}\n", cwd.display()).as_bytes());
}

fn main() {
    let parent = env::current_dir().unwrap();
    let root = Path::new(BASE);
    fs::create_dir(root).unwrap();
    let a = root.join("a");
    let b = root.join("b");
    let decoy = root.join("decoy");
    let bad = root.join("bad");
    let directory = root.join("directory");
    for dir in [&a, &b, &decoy, &bad, &directory] {
        fs::create_dir(dir).unwrap();
    }
    let bytes_a = fs::read("/app/path_tool_a").unwrap();
    let bytes_b = fs::read("/app/path_tool_b").unwrap();
    // These are newly created real native executable files, not different
    // argv[0] aliases for the same executable.
    fs::write(a.join("tool"), &bytes_a).unwrap();
    fs::write(b.join("tool"), &bytes_b).unwrap();
    fs::write(decoy.join("tool"), &bytes_a).unwrap();
    fs::write(bad.join("tool"), b"not an executable").unwrap();
    fs::create_dir(directory.join("tool")).unwrap();
    let inherited = format!("{}:{}", a.display(), b.display());
    let reverse = format!("{}:{}", b.display(), a.display());
    let miss_then_b = format!("{}/absent:{}", BASE, b.display());
    let old = env::var_os("PATH");
    // This standalone fixture has no threads or foreign environment writers.
    unsafe { env::set_var("PATH", &inherited); }
    verify(&mut child("tool"), 'A', "tool", &parent, &inherited);
    verify(child("tool").env("PATH", &reverse).current_dir(&decoy), 'B', "tool", &decoy, &reverse);
    verify(child("tool").env_clear().env("PATH", &miss_then_b), 'B', "tool", &parent, &miss_then_b);
    assert_eq!(env::var("PATH").unwrap(), inherited);

    // Empty and relative entries must never cause implicit cwd execution.
    assert_eq!(child("tool").env("PATH", ":.:relative::").current_dir(&decoy).output().unwrap_err().kind(), io::ErrorKind::NotFound);
    for _ in 0..3 {
        assert_eq!(child("tool").env_remove("PATH").output().unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(child("tool").env_clear().output().unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    // Explicit slash-containing names don't consult PATH. The relative
    // launch uses the native child's cwd, not the parent working directory.
    verify(child("./tool").env_clear().current_dir(&decoy), 'A', "./tool", &decoy, "");
    let absolute = b.join("tool");
    verify(child(absolute.to_str().unwrap()).env_clear().current_dir(&decoy), 'B', absolute.to_str().unwrap(), &decoy, "");
    assert_eq!(env::current_dir().unwrap(), parent);

    // Preserve native failures rather than launching a later executable.
    let bad_then_b = format!("{}:{}", bad.display(), b.display());
    assert_eq!(child("tool").env("PATH", bad_then_b).output().unwrap_err().raw_os_error(), Some(5)); // native invalid ELF
    let dir_then_b = format!("{}:{}", directory.display(), b.display());
    assert_eq!(child("tool").env("PATH", dir_then_b).output().unwrap_err().raw_os_error(), Some(21)); // EISDIR
    assert_eq!(child("").output().unwrap_err().kind(), io::ErrorKind::InvalidInput);
    assert_eq!(child("no\0tool").output().unwrap_err().kind(), io::ErrorKind::InvalidInput);
    // User-supplied env[16x128] and argv[16x128] bounds remain native.
    assert_eq!(child("tool").env_clear().env("PATH", "x".repeat(124)).output().unwrap_err().kind(), io::ErrorKind::ArgumentListTooLong);
    verify(child("tool").env("PATH", &reverse), 'B', "tool", &parent, &reverse);
    unsafe {
        match old {
            Some(value) => env::set_var("PATH", value),
            None => env::remove_var("PATH"),
        }
    }
    for dir in [&a, &b, &decoy, &bad] {
        fs::remove_file(dir.join("tool")).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    fs::remove_dir(directory.join("tool")).unwrap();
    fs::remove_dir(directory).unwrap();
    fs::remove_dir(root).unwrap();
    assert!(!root.exists());
    println!("DUNIT_PUBLIC_RUST_PATH_PASS inherited=ordered override=child-env missing=fallback implicit-cwd=refused literal=child-cwd native-errors=preserved");
    std::process::exit(53);
}
