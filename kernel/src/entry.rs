#![no_std]
#![cfg_attr(target_arch = "x86_64", feature(allocator_ext))]
#![cfg_attr(test, feature(custom_test_frameworks))]

// Both architectures build the same Green Tea kernel crate. Until the rest of
// the kernel is ported only its bootstrap memory, archive and IRQ
// qualification path is reachable on ARM64.
#[cfg(target_arch = "x86_64")]
include!("lib.rs");
pub(crate) mod arch;
#[path = "memory/user_vm.rs"]
pub mod user_vm;
#[cfg(target_arch = "aarch64")]
extern crate alloc;
#[cfg(target_arch = "aarch64")]
mod allocator;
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
#[path = "memory/pmm_pool.rs"]
pub mod pmm_pool;
#[cfg(target_arch = "aarch64")]
pub mod sync;
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
compile_error!("unsupported Green Tea architecture");
