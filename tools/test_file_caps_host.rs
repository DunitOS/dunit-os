//! Exercises VFS open descriptions and capabilities over MemFS and DunitFS.
#![feature(allocator_ext)]
extern crate alloc;
#[allow(dead_code)]
#[path = "../kernel/src/native_call.rs"] mod native_call;
#[allow(dead_code)]
#[path = "../kernel/src/allocator_core.rs"] mod stat_allocator_core;
mod allocator { pub use crate::stat_allocator_core::KernelHeapStats; }
#[path = "../kernel/src/native_system_stats.rs"] mod native_system_stats;
#[path = "../kernel/src/native_read.rs"] mod native_read;
#[path = "../kernel/src/native_file_meta.rs"] mod native_file_meta;
#[path = "../kernel/src/native_cwd.rs"] mod native_cwd;
#[path = "../kernel/src/native_write.rs"] mod native_write;
#[allow(dead_code)]
#[path = "../kernel/src/arch/mod.rs"]
mod arch;
#[path = "../kernel/src/sync.rs"]
mod actual_sync;
mod sync {
    pub use crate::actual_sync::{OnceCell, SpinLock, SpinLockGuard};
}
mod serial {
    pub fn serial_write(_: &str) {}
}
use serial::serial_write;
mod clock {
    pub fn monotonic_ns() -> u64 {
        0
    }
}
mod drivers {
    #[allow(dead_code)]
    pub mod audio {
        pub enum Error {
            Busy,
            WouldBlock,
            Underrun,
            InvalidPcm,
            NoController,
            NoOutput,
            Offline,
            InvalidBar,
            OutOfMemory,
            Timeout(&'static str),
            ControllerFault,
        }
        pub struct Output;
        impl Output {
            pub fn open() -> Result<Self, Error> {
                unreachable!("host VFS fixtures do not open audio")
            }
            pub fn write(&self, _: &[u8]) -> Result<usize, Error> {
                unreachable!("host VFS fixtures do not write audio")
            }
            pub fn drain(&self) -> Result<(), Error> {
                unreachable!("host VFS fixtures do not drain audio")
            }
        }
    }
    pub mod block {
        include!("../kernel/src/drivers/block.rs");
    }
    pub mod registry {
        include!("../kernel/src/drivers/registry.rs");
    }
}
#[path = "../kernel/src/storage/gpt.rs"]
mod gpt;
#[path = "../kernel/src/storage/policy.rs"]
mod policy;
#[path = "../kernel/src/storage/boot_disk.rs"]
mod boot_disk;
mod storage {
    pub(crate) use crate::{boot_disk, gpt, policy};
}
#[path = "../kernel/src/fs/dunitfs.rs"]
mod dunitfs;
#[path = "../kernel/src/fs/dunitfs_readonly.rs"]
mod dunitfs_readonly;
#[path = "../kernel/src/native_fsck.rs"]
mod native_fsck;
#[path = "../kernel/src/descriptor_slots.rs"]
mod descriptor_slots;
mod dunitfs_metadata_host;
mod memfs_growth_host;
mod dunitfs_resize_host;
mod dunitfs_v3_host;
mod dunitfs_recovery_device;
mod dunitfs_publication_host;
#[path = "../kernel/src/storage/installed_session_contract.rs"]
mod installed_session_contract;
#[path = "../kernel/src/storage/installed_seat_policy.rs"]
mod installed_seat_policy;
mod installed_session_host;
#[path = "../kernel/src/elf/parser.rs"]
mod elf_parser;
use elf_parser::ElfError;
#[path = "../kernel/src/elf/interpreter.rs"]
mod elf_interpreter;
mod installed_interpreter_host;
mod initrd {
    pub struct Entry {
        pub name: alloc::string::String,
        pub data: &'static [u8],
    }
    pub struct Archive;
    impl Archive {
        pub fn entries(&self) -> alloc::vec::IntoIter<Entry> {
            alloc::vec::Vec::new().into_iter()
        }
    }
    pub fn get_initrd() -> Option<Archive> {
        None
    }
}
#[path = "../kernel/src/task_identity.rs"]
mod task_identity;
#[path = "../kernel/src/process/lineage.rs"]
mod lineage;
mod process {
    pub(super) use crate::lineage::Principal as NativePrincipal;
}
#[path = "../kernel/src/fs/types.rs"]
mod types;
#[path = "../kernel/src/fs/root.rs"]
mod root;
#[path = "../kernel/src/fs/file_cap.rs"]
pub mod file_cap;
// Include the unchanged production MemFS and the isolated policy as its
// private child only in this harness. Other MemFS users never compile or
// obtain access to the unconnected workspace policy.
pub mod memfs {
    include!("../kernel/src/fs/memfs.rs");
    mod owned_workspace {
        include!("../kernel/src/fs/owned_workspace.rs");
    }
}
#[path = "../kernel/src/fs/vfs.rs"]
pub mod vfs;
#[path = "../kernel/src/fs/owner_refs.rs"]
mod owner_refs;
#[path = "../kernel/src/fs/devfs.rs"]
mod devfs;
mod entropy {
    pub(crate) const RESEED_BYTES: usize = 64 * 1024;
    pub(crate) fn try_fill_bytes(_: &mut [u8]) -> Result<(), ()> {
        unreachable!("host capability fixture uses MemFS")
    }
    pub(crate) fn mix_untrusted_bytes(_: &[u8]) {
        unreachable!("host capability fixture uses MemFS")
    }
}
mod page_cache {
    pub fn invalidate_file(_: usize, _: u64) {}
}
mod fs {
    pub use crate::{memfs, vfs};
    pub(crate) use crate::dunitfs;
}
use vfs::{FileSystem, FileType, OpenFlags as F, VfsError as E};
// The real kernel is UP; its VFS resolve scratch buffer is shared.
static KERNEL: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn tree() -> vfs::VirtualFileSystem {
    let mut backend = memfs::MemFs::new();
    backend.mkdir("/tmp/source").unwrap();
    backend.mkdir("/tmp/dest").unwrap();
    backend.add_file("/tmp/source/old", b"original".to_vec());
    let mut vfs = vfs::VirtualFileSystem::new();
    vfs.mount("/", std::sync::Arc::new(sync::SpinLock::new(backend))).unwrap();
    vfs
}
#[test]
fn moved_directory_and_child_keep_identity_without_ambient_path_authority() {
    let _up = KERNEL.lock().unwrap();
    let mut v = tree();
    let source = v
        .open_capability("/", "/tmp/source", F::READ_WRITE)
        .unwrap();
    let child = source.child("old", F::READ).unwrap();
    let dest = v.open_capability("/", "/tmp/dest", F::READ_WRITE).unwrap();
    assert_eq!(
        source.relation(&dest),
        Ok(dunit_file_cap_abi::Relation::Unrelated)
    );
    assert_eq!(
        source.relation(&child),
        Ok(dunit_file_cap_abi::Relation::SourceAncestor)
    );
    source.move_to(&dest, "moved").unwrap();
    assert_eq!(
        source.relation(&dest),
        Ok(dunit_file_cap_abi::Relation::DestinationAncestor)
    );
    let mut bytes = [0; 32];
    let n = child.read_at(0, &mut bytes).unwrap();
    assert_eq!(&bytes[..n], b"original");
    assert_eq!(source.readdir().unwrap()[0].name(), "old");
    assert_eq!(
        source.child("old", F::READ).unwrap().stat().unwrap().size,
        8
    );
    assert_eq!(
        v.open_capability("/", "/tmp/source", F::READ).err(),
        Some(E::NotFound)
    );
    assert_eq!(source.move_to(&source, "cycle"), Err(E::InvalidPath));
}
#[test]
fn unlinked_file_is_not_rebound_when_the_name_is_reused() {
    let _up = KERNEL.lock().unwrap();
    let mut v = tree();
    let dir = v
        .open_capability("/", "/tmp/source", F::READ_WRITE)
        .unwrap();
    let old = dir.child("old", F::READ_WRITE).unwrap();
    old.remove().unwrap();
    let new = dir
        .create_child("old", FileType::File, F::READ_WRITE)
        .unwrap();
    new.write_at(0, b"new").unwrap();
    let mut bytes = [0; 32];
    let n = old.read_at(0, &mut bytes).unwrap();
    assert_eq!(&bytes[..n], b"original");
    assert_eq!(old.remove(), Err(E::NotFound));
    let n = new.read_at(0, &mut bytes).unwrap();
    assert_eq!(&bytes[..n], b"new");
}
#[test]
fn scoped_children_rights_and_no_overwrite_or_cross_backend_move() {
    let _up = KERNEL.lock().unwrap();
    let mut v = tree();
    let readonly = v.open_capability("/", "/tmp/source", F::READ).unwrap();
    assert_eq!(
        readonly
            .create_child("x", FileType::File, F::READ_WRITE)
            .err(),
        Some(E::PermissionDenied)
    );
    let child = readonly.child("old", F::READ).unwrap();
    assert_eq!(child.write_at(0, b"bad"), Err(E::PermissionDenied));
    for path in [
        "../dest",
        "/tmp/dest",
        "a/../old",
        "./old",
        "a//b",
        "",
        "a\0b",
    ] {
        assert_eq!(readonly.child(path, F::READ).err(), Some(E::InvalidPath));
    }
    let dir = v
        .open_capability("/", "/tmp/source", F::READ_WRITE)
        .unwrap();
    let writable = dir.child("old", F::READ_WRITE).unwrap();
    assert_eq!(writable.move_to(&dir, "old"), Ok(()));
    dir.create_child("occupied", FileType::File, F::READ_WRITE)
        .unwrap();
    assert_eq!(writable.move_to(&dir, "occupied"), Err(E::AlreadyExists));
    let mut another = tree();
    let other = another
        .open_capability("/", "/tmp/dest", F::READ_WRITE)
        .unwrap();
    assert_eq!(writable.move_to(&other, "x"), Err(E::Unsupported));
    assert_eq!(
        writable.relation(&other),
        Ok(dunit_file_cap_abi::Relation::DifferentBackend)
    );
    assert_eq!(dir.read_at(0, &mut [0]), Err(E::IsADirectory));
}
#[test]
fn directory_enumeration_is_complete_and_does_not_truncate_long_names() {
    let _up = KERNEL.lock().unwrap();
    let mut v = tree();
    let dir = v.open_capability("/", "/tmp/dest", F::READ_WRITE).unwrap();
    for i in 0..100 {
        dir.create_child(&format!("item-{i}"), FileType::File, F::READ_WRITE)
            .unwrap();
    }
    assert_eq!(dir.readdir().unwrap().len(), 100);
    dir.create_child(&"x".repeat(65), FileType::File, F::READ_WRITE)
        .unwrap();
    assert_eq!(dir.readdir(), Err(E::FileTooBig));
}

#[test]
fn ancestry_uses_inode_locations_and_component_boundaries_after_rename() {
    let _up = KERNEL.lock().unwrap();
    let mut v = tree();
    let root = v.open_capability("/", "/tmp", F::READ_WRITE).unwrap();
    let a = root
        .create_child("a", FileType::Directory, F::READ_WRITE)
        .unwrap();
    let ab = root
        .create_child("ab", FileType::Directory, F::READ_WRITE)
        .unwrap();
    assert_eq!(a.relation(&ab), Ok(dunit_file_cap_abi::Relation::Unrelated));
    let child = a
        .create_child("nested", FileType::Directory, F::READ_WRITE)
        .unwrap();
    assert_eq!(
        a.relation(&child),
        Ok(dunit_file_cap_abi::Relation::SourceAncestor)
    );
    child.move_to(&ab, "moved").unwrap();
    assert_eq!(
        a.relation(&child),
        Ok(dunit_file_cap_abi::Relation::Unrelated)
    );
    assert_eq!(
        ab.relation(&child),
        Ok(dunit_file_cap_abi::Relation::SourceAncestor)
    );
}


#[test]
fn installed_namespace_switch_is_atomic_and_tmp_has_no_synthetic_base_tree() {
    let _up = KERNEL.lock().unwrap();
    let mut vfs = tree();
    let mounted = |name| {
        let mut mem = memfs::MemFs::without_base_dirs();
        mem.add_file(name, b"fixture".to_vec());
        std::sync::Arc::new(sync::SpinLock::new(mem))
    };

    let handle = vfs.open_at("/", "/tmp/source/old", F::READ).unwrap();
    assert_eq!(
        vfs.publish_installed_root(mounted("system-file"), mounted("data-file")),
        Err(E::Busy),
    );
    assert!(vfs.stat_at("/", "/tmp/source/old").is_ok());
    assert_eq!(vfs.stat_at("/", "/system-file").err(), Some(E::NotFound));
    vfs.close(handle).unwrap();

    vfs.publish_installed_root(mounted("system-file"), mounted("data-file")).unwrap();
    assert!(vfs.stat_at("/", "/system-file").is_ok());
    assert!(vfs.stat_at("/", "/persist/data-file").is_ok());
    assert_eq!(vfs.stat_at("/", "/tmp/source/old").err(), Some(E::NotFound));
    assert_eq!(vfs.stat_at("/", "/tmp/app").err(), Some(E::NotFound));
    assert!(vfs.create_at("/", "/tmp/volatile-file").is_ok());
}

#[test]
fn native_cwd_owns_snapshot_and_resolves_against_real_vfs() {
    use native_cwd::WorkingDirectory;
    use native_call::numbers::{EACCES, EFAULT, EINVAL, ENAMETOOLONG, ENOENT, ENOTDIR};
    let _up = KERNEL.lock().unwrap();
    let mut v = tree();
    let root = WorkingDirectory::root();
    let parent = root.resolve("/tmp/source", |p| v.stat_at("/", p).map_err(native_read::vfs_error_to_errno)).unwrap();
    let inherited = parent.clone();
    let child = inherited.resolve("../dest", |p| v.stat_at("/", p).map_err(native_read::vfs_error_to_errno)).unwrap();
    assert_eq!(parent.as_str(), "/tmp/source");
    assert_eq!(child.as_str(), "/tmp/dest");
    assert_eq!(child.resolve("../source/old", |p| v.stat_at("/", p).map_err(native_read::vfs_error_to_errno)), Err(ENOTDIR));
    assert_eq!(child.resolve("missing", |p| v.stat_at("/", p).map_err(native_read::vfs_error_to_errno)), Err(ENOENT));
    assert_eq!(child.resolve("../source", |_| Err(EACCES)), Err(EACCES));
    assert_eq!(child.as_str(), "/tmp/dest");
    let mut bytes=[0xa5; 32];
    assert_eq!(parent.report(0, |_| panic!("zero length copies")), EINVAL);
    assert_eq!(parent.report(parent.len(), |_| panic!("short buffer copies")), ENAMETOOLONG);
    assert_eq!(parent.report(bytes.len(), |b| { bytes[..b.len()].copy_from_slice(b); Ok(()) }), parent.len() as i64);
    assert_eq!(&bytes[..parent.len()+1], b"/tmp/source\0");
    assert!(bytes[parent.len()+1..].iter().all(|b| *b==0xa5));
    assert_eq!(parent.report(32, |b| { assert_eq!(b, b"/tmp/source\0"); Err(EFAULT) }), EFAULT);
}

#[test]
fn native_cwd_path_wire_preserves_validated_bound_and_errors() {
    use native_call::numbers::{EFAULT, EINVAL, ENAMETOOLONG};
    assert_eq!(native_cwd::copy_user_path(257, |_| panic!("oversized path copied")), Err(ENAMETOOLONG));
    assert_eq!(native_cwd::copy_user_path(3, |_| Ok(vec![b'a', 0, b'b'])), Err(EINVAL));
    assert_eq!(native_cwd::copy_user_path(1, |_| Ok(vec![0xff])), Err(EINVAL));
    assert_eq!(native_cwd::copy_user_path(1, |_| Ok(vec![])), Err(EFAULT));
    assert_eq!(native_cwd::copy_user_path(1, |_| Err(EFAULT)), Err(EFAULT));
    assert_eq!(native_cwd::copy_user_path(0, |_| Ok(vec![])).unwrap(), "");
    assert_eq!(native_cwd::copy_user_path(256, |n| Ok(vec![b'x'; n])).unwrap().len(), 256);
}

#[test]
fn advisory_access_uses_native_memfs_inode_policy_without_mutating_it() {
    use vfs::PathAccess;
    let mut fs = memfs::MemFs::new();
    fs.mkdir("/tmp/work").unwrap();
    fs.add_file("/tmp/work/file", b"seed".to_vec());
    fs.add_static_file("/tmp/work/frozen", b"frozen");
    fs.mkdir("/system").unwrap();
    fs.mkdir("/system/libexec").unwrap();
    fs.add_file("/system/libexec/service", b"boot".to_vec());
    fs.seal_boot_services();
    let mode = |bits| PathAccess::from_wire(bits).unwrap();
    assert_eq!(PathAccess::from_wire(8), Err(E::InvalidInput));
    assert_eq!(PathAccess::from_wire(1 << 32), Err(E::InvalidInput));
    let before = fs.stats();
    assert_eq!(fs.path_access("/tmp/work", mode(7)), Ok(()));
    assert_eq!(fs.path_access("/tmp/work/file", mode(6)), Ok(()));
    assert_eq!(fs.path_access("/tmp/work/file", mode(1)), Err(E::Unsupported));
    assert_eq!(fs.path_access("/tmp/work/frozen", mode(4)), Ok(()));
    assert_eq!(fs.path_access("/tmp/work/frozen", mode(2)), Err(E::PermissionDenied));
    assert_eq!(fs.path_access("/system/libexec/service", mode(6)), Err(E::PermissionDenied));
    assert_eq!(fs.path_access("/tmp/work/missing", mode(0)), Err(E::NotFound));
    assert_eq!(fs.path_access("/tmp/work/missing", mode(6)), Err(E::NotFound));
    fs.add_device("/tmp/work/device");
    assert_eq!(fs.path_access("/tmp/work/device", mode(0)), Ok(()));
    assert_eq!(fs.path_access("/tmp/work/device", mode(4)), Err(E::Unsupported));
    let after = fs.stats();
    assert_eq!(before.files, after.files);
    assert_eq!(before.bytes, after.bytes);
    assert_eq!(before.open_handles, after.open_handles);
    let handle = fs.open("/tmp/work/file", F::WRITE).unwrap();
    fs.write(handle, b"live").unwrap();
    fs.close(handle).unwrap();
    let handle = fs.open("/tmp/work/frozen", F::WRITE).unwrap();
    assert_eq!(fs.write(handle, b"bad"), Err(E::PermissionDenied));
    fs.close(handle).unwrap();
}
