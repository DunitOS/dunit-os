//! CPU-local architectural mechanisms. HAL ownership is below scheduling,
//! memory, VFS and IPC policy. Only equivalent operations are shared; x86
//! port I/O, GS-based context and legacy interrupt controller stay x86-only.
#[cfg(target_arch="x86_64")]
#[path="x86_64/irq.rs"]
pub(crate) mod local_irq;
#[cfg(target_arch="aarch64")]
#[path="aarch64/irq.rs"]
pub(crate) mod local_irq;

#[cfg(target_arch="x86_64")]
#[path="x86_64/port.rs"]
pub(crate) mod port;
#[cfg(target_arch="x86_64")]
#[path="x86_64/uart.rs"]
pub(crate) mod uart;
#[cfg(all(target_arch="x86_64",target_os="none"))]
#[path="x86_64/cpu_local.rs"]
mod cpu_local;
#[cfg(all(target_arch="x86_64",target_os="none"))]
#[path="x86_64/platform.rs"]
mod platform;

#[cfg(not(any(target_arch="x86_64",target_arch="aarch64")))]
compile_error!("No Green Tea CPU architecture implementation");

#[cfg(target_arch="x86_64")]
#[path="x86_64/descriptors.rs"]
mod descriptors;
#[cfg(all(target_arch="x86_64",target_os="none"))]
#[path="x86_64/descriptor_runtime.rs"]
mod descriptor_runtime;

#[cfg(all(target_arch="x86_64",target_os="none"))]
#[path="x86_64/boot_options.rs"]
mod boot_options;
#[cfg(all(target_arch="x86_64",target_os="none"))]
#[path="x86_64/limine.rs"]
mod limine;
#[cfg(all(target_arch="x86_64",target_os="none"))]
#[path="x86_64/boot.rs"]
mod boot;
#[cfg(all(target_arch="x86_64",target_os="none"))]
#[path="x86_64/machine_entry.rs"]
mod machine_entry;

#[cfg(target_arch="aarch64")]
#[path="aarch64/vectors.rs"]
pub(crate) mod vectors;

#[cfg(all(target_arch="x86_64",target_os="none"))]
#[path="x86_64/registers.rs"]
mod registers;
#[cfg(all(target_arch="x86_64",target_os="none"))]
#[path="x86_64/apic.rs"]
mod apic;
#[cfg(all(target_arch="x86_64",target_os="none"))]
#[path="x86_64/mp_state.rs"]
mod mp_state;
#[cfg(all(target_arch="x86_64",target_os="none"))]
#[path="x86_64/mp.rs"]
mod mp;

#[cfg(all(target_arch="x86_64",target_os="none"))]
#[path="x86_64/context_entry.rs"]
mod context_entry;
#[cfg(all(target_arch="x86_64",target_os="none"))]
#[path="x86_64/interrupt_entry.rs"]
mod interrupt_entry;

#[cfg(all(target_arch="x86_64",target_os="none"))]
#[path="x86_64/syscall_entry.rs"]
mod syscall_entry;

#[cfg(target_arch="aarch64")]
#[path="aarch64/timer.rs"]
pub(crate) mod timer;

#[cfg(all(target_arch="x86_64",target_os="none"))]
#[path="x86_64/user_context.rs"]
pub(crate) mod user_context;
#[cfg(target_arch="aarch64")]
#[path="aarch64/user_context.rs"]
pub(crate) mod user_context;
