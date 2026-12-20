//! Exercise the real session interpreter reader over independent VFS backends.
use crate::elf_interpreter::{installed_interpreter_path, read_installed_interpreter, MAX_INTERP_BYTES};
use crate::memfs::MemFs;
use crate::vfs::{Backend, FileSystem, VirtualFileSystem, VfsError};
use crate::{sync::SpinLock, ElfError};
use std::sync::Arc;

const NATIVE: &str = "/system/lib/ld-musl-x86_64.so.1";

fn volume(contents: Option<Vec<u8>>) -> MemFs {
    let mut fs = MemFs::without_base_dirs();
    fs.mkdir("/system").unwrap();
    fs.mkdir("/system/lib").unwrap();
    if let Some(contents) = contents {
        fs.add_file(NATIVE, contents);
    }
    fs
}

fn backend(fs: MemFs) -> Backend {
    Arc::new(SpinLock::new(fs))
}

fn shadow() -> Backend {
    let mut fs = MemFs::without_base_dirs();
    fs.mkdir("/lib").unwrap();
    fs.add_file("/lib/ld-musl-x86_64.so.1", b"longest-prefix alias".to_vec());
    backend(fs)
}

#[test]
fn interpreter_uses_published_system_not_archive_or_namespace_alias() {
    let _kernel = crate::KERNEL.lock().unwrap();
    let mut ns = VirtualFileSystem::new();
    let archive = backend(volume(Some(b"archive".to_vec())));
    let sys = backend(volume(Some(b"read-only System bytes".to_vec())));
    let mut data = volume(Some(b"Data".to_vec()));
    data.mkdir("/apps").unwrap();
    data.add_file("/apps/native-user-app", b"unprivileged user ELF".to_vec());
    let data = backend(data);

    ns.mount("/", archive.clone()).unwrap();
    assert!(matches!(ns.pin_installed_system(), Err(VfsError::NotFound)));
    assert!(matches!(
        read_installed_interpreter(NATIVE, || ns.pin_installed_system()),
        Err(ElfError::UnsupportedDynamicLinking)
    ));
    // A legacy activation likewise never grants installed-session provenance.
    ns.publish_installed_root(sys.clone(), data.clone()).unwrap();
    assert!(matches!(ns.pin_installed_system(), Err(VfsError::NotFound)));

    let mut ns = VirtualFileSystem::new();
    ns.mount("/", archive).unwrap();
    ns.publish_installed_session(sys, data).unwrap();
    ns.mount("/system", shadow()).unwrap();
    // Ordinary namespace resolution sees the longer alias yet the loader is
    // pinned to the original System backend. Data remains accessible.
    assert_eq!(ns.stat_at("/", NATIVE).unwrap().size, b"longest-prefix alias".len());
    assert_eq!(
        ns.stat_at("/", "/persist/apps/native-user-app").unwrap().size,
        b"unprivileged user ELF".len()
    );
    assert_eq!(
        read_installed_interpreter(NATIVE, || ns.pin_installed_system()).unwrap(),
        b"read-only System bytes"
    );
}

#[test]
fn absent_wrong_or_nonregular_native_interpreter_has_no_fallback() {
    let _kernel = crate::KERNEL.lock().unwrap();
    for path in [
        "/persist/system/lib/ld-musl-x86_64.so.1",
        "/system/lib/libc.so",
        "system/lib/ld-musl-x86_64.so.1",
        "/system/lib/./ld-musl-x86_64.so.1",
        "/system/lib/ld-musl-x86_64.so.1/",
    ] {
        assert!(!installed_interpreter_path(path));
        assert!(matches!(
            read_installed_interpreter(path, || panic!("wrong path reached the System backend")),
            Err(ElfError::UnsupportedDynamicLinking)
        ), "{path}");
    }

    assert!(installed_interpreter_path(NATIVE));
    for contents in [None, Some(vec![]), Some(vec![0; MAX_INTERP_BYTES + 1])] {
        let mut ns = VirtualFileSystem::new();
        ns.mount("/", backend(volume(Some(b"archive".to_vec())))).unwrap();
        ns.publish_installed_session(
            backend(volume(contents)), backend(volume(Some(b"Data".to_vec()))),
        ).unwrap();
        ns.mount("/system", shadow()).unwrap();
        assert_eq!(ns.stat_at("/", NATIVE).unwrap().size, b"longest-prefix alias".len());
        assert!(matches!(
            read_installed_interpreter(NATIVE, || ns.pin_installed_system()),
            Err(ElfError::UnsupportedDynamicLinking)
        ));
    }
    let mut sys = volume(None);
    sys.mkdir(NATIVE).unwrap();
    let mut ns = VirtualFileSystem::new();
    ns.mount("/", backend(volume(None))).unwrap();
    ns.publish_installed_session(backend(sys), backend(volume(None))).unwrap();
    assert!(matches!(
        read_installed_interpreter(NATIVE, || ns.pin_installed_system()),
        Err(ElfError::UnsupportedDynamicLinking)
    ));
}
