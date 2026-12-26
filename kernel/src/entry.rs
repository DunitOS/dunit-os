#![no_std]
#![cfg_attr(any(target_arch = "x86_64", target_arch = "aarch64"), feature(allocator_ext))]
#![cfg_attr(test, feature(custom_test_frameworks))]

// Both architectures build the same Green Tea kernel crate. Until the rest of
// the kernel is ported only its bootstrap memory, archive and IRQ
// qualification path is reachable on ARM64.
#[cfg(target_arch = "x86_64")]
include!("lib.rs");
pub(crate) mod arch;
#[path = "drivers/virtio_split_ring.rs"]
mod virtio_split_ring;
#[cfg(any(target_arch="x86_64",feature="arm-el0-probe",test))]
pub(crate) mod task_context;
#[cfg(any(target_arch="x86_64",feature="arm-el0-probe",test))]
pub(crate) mod execution_admission;
#[cfg(any(target_arch="x86_64",feature="arm-el0-probe",test))]
pub(crate) mod task_lifecycle;
#[cfg(any(target_arch="x86_64",feature="arm-el0-probe",test))]
pub(crate) mod task_identity;
#[cfg(any(target_arch="x86_64",feature="arm-el0-probe",test))]
pub(crate) mod native_wait_status;
#[cfg(any(target_arch="x86_64",feature="arm-el0-probe",test))]
pub(crate) mod native_wait_set;
#[cfg(any(target_arch="x86_64",feature="arm-el0-probe",test))]
pub(crate) mod native_poll;
#[cfg(any(target_arch="x86_64",feature="arm-el0-probe",test))]
pub(crate) mod runnable_queue;
// Native call numbers and register envelopes do not grant any service. ARM
// compiles the boundary only for its private, opt-in EL0 qualification today.
#[cfg(any(target_arch = "x86_64", all(target_arch = "aarch64", feature = "arm-el0-probe")))]
mod native_call;
#[cfg(any(target_arch = "x86_64", all(target_arch = "aarch64", feature = "arm-el0-probe")))]
mod native_services;
#[cfg(any(target_arch = "x86_64", all(target_arch = "aarch64", feature = "arm-el0-probe")))]
mod native_system_stats;
#[cfg(any(target_arch = "x86_64", all(target_arch = "aarch64", feature = "arm-el0-probe")))]
mod native_read;
#[cfg(any(target_arch = "x86_64", all(target_arch = "aarch64", feature = "arm-el0-probe")))]
mod native_file_meta;
#[cfg(any(target_arch = "x86_64", all(target_arch = "aarch64", feature = "arm-el0-probe")))]
mod native_fd_control;
#[cfg(any(target_arch = "x86_64", all(target_arch = "aarch64", feature = "arm-el0-probe")))]
mod native_cwd;
#[cfg(any(target_arch = "x86_64", all(target_arch = "aarch64", feature = "arm-el0-probe")))]
mod native_write;
#[cfg(any(target_arch = "x86_64", all(target_arch = "aarch64", feature = "arm-el0-probe")))]
mod native_mmap;
#[cfg(any(target_arch = "x86_64", all(target_arch = "aarch64", feature = "arm-el0-probe")))]
mod native_fsck;
#[cfg(any(target_arch = "x86_64", all(target_arch = "aarch64", feature = "arm-el0-probe"), test))]
mod descriptor_slots;
#[path = "memory/user_vm.rs"]
pub mod user_vm;
#[cfg(target_arch = "aarch64")]
extern crate alloc;
#[cfg(target_arch = "aarch64")]
mod allocator;
#[path = "drivers/virtio_pci_caps.rs"]
mod virtio_pci_caps;
#[cfg(target_arch = "x86_64")]
#[path = "drivers/virtio_modern_pci.rs"]
mod virtio_modern_pci;
#[cfg(target_arch="aarch64")]
pub mod clock;
#[cfg(target_arch = "aarch64")]
#[path = "memory/boot_frames.rs"]
pub mod boot_frames;
#[cfg(target_arch = "aarch64")]
#[path = "../../hal/arch/aarch64/boot.rs"]
mod bootstrap;
#[cfg(target_arch = "aarch64")]
#[path = "elf/decoder.rs"]
pub mod elf_decoder;
#[cfg(all(target_arch = "aarch64", feature = "arm-el0-probe"))]
mod exec_limits;
#[cfg(all(target_arch = "aarch64", feature = "arm-el0-probe"))]
#[path = "elf/initial_stack.rs"]
mod initial_stack;
// Shared immutable initrd decoder and store.
mod initrd_archive;
#[cfg(target_arch = "aarch64")]
pub mod initrd;
#[cfg(target_arch = "aarch64")]
pub mod fs;
#[cfg(target_arch = "aarch64")]
#[path = "memory/pmm_pool.rs"]
pub mod pmm_pool;
#[cfg(target_arch = "aarch64")]
pub mod sync;
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
compile_error!("unsupported Green Tea architecture");
