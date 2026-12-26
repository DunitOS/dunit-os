//! Architecture-specific native Dunit syscall register bridges.
//!
//! The syscall number manifest, argument meanings and negative errno returns
//! remain common. The x86-64 ABI v0 register mapping is unchanged. The new
//! AArch64 bridge selects SVC #0 and must be paired with the corresponding
//! kernel EL0 exception/dispatch implementation; compiling it alone is not
//! evidence that a guest runs these programs.

#[cfg(target_arch = "aarch64")]
mod aarch64;
#[cfg(target_arch = "x86_64")]
mod x86_64;

#[cfg(target_arch = "aarch64")]
pub use aarch64::*;
#[cfg(target_arch = "x86_64")]
pub use x86_64::*;

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
compile_error!("native Dunit syscall mapping is not defined for this architecture");
