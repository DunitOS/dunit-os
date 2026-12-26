//! Standalone host execution of the actual kernel immutable initrd store.
extern crate alloc;
#[allow(dead_code)]
#[path = "../kernel/src/arch/mod.rs"]
mod arch;
#[allow(dead_code)]
#[path = "../kernel/src/sync.rs"]
mod sync;
#[allow(dead_code)]
#[path = "../kernel/src/initrd_archive.rs"]
mod initrd_archive;
#[allow(dead_code)]
mod initrd {
    include!("../kernel/src/initrd.rs");
    #[cfg(test)]
    mod tests {
        use super::*;

        const ROOT: &[u8] = b"DUNITRD1\x02\0\0\0\x01\0\0\0\x02\0\0\0abc\x01\0\0\0\x01\0\0\0de";
        const LATE_TRUNCATED: &[u8] = b"DUNITRD1\x02\0\0\0\x01\0\0\0\x02\0\0\0abc\x01\0\0\0\x02\0\0\0de";

        #[test]
        fn complete_immutable_store_publishes_once_without_copying_payloads() {
            assert_eq!(file_count(), 0);
            assert!(get_initrd().is_none());
            set_module(ROOT.as_ptr(), ROOT.len());
            assert_eq!(init(), Ok(2));
            let store = get_initrd().unwrap();
            let entries = store.entries();
            assert_eq!(entries[0].name, "a");
            assert_eq!(entries[0].data, b"bc");
            assert_eq!(entries[0].data.as_ptr(), ROOT[21..].as_ptr());
            assert_eq!(entries[1].name, "d");
            assert_eq!(entries[1].data, b"e");
            assert_eq!(entries[1].data.as_ptr(), ROOT[32..].as_ptr());
            assert_eq!(init(), Ok(2));
            assert!(core::ptr::eq(store, get_initrd().unwrap()));
            assert_eq!(file_count(), 2);
        }

        #[test]
        fn late_invalid_entry_aborts_whole_parse() {
            assert!(matches!(parse_archive(LATE_TRUNCATED), Err(LoadError::Truncated)));
        }
    }
}
