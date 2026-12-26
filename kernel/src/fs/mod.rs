#[cfg(target_arch = "x86_64")]
pub mod devfs;
#[cfg(target_arch = "x86_64")]
pub mod file_cap;
#[cfg(target_arch = "x86_64")]
pub mod dunitfs;
#[cfg(all(target_arch = "aarch64", feature = "arm-el0-probe"))]
#[path = "dunitfs_readonly.rs"]
pub(crate) mod dunitfs;
pub mod memfs;
pub(crate) mod owner_refs;
pub(crate) mod root;
pub mod types;
#[cfg(target_arch = "x86_64")]
pub mod page_cache;
pub mod vfs;
