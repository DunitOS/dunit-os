//! Closed startup for the separately selected installed desktop. The command
//! line chooses resources only. In installed roots, ordinary spawn cannot bind the seat.
use core::sync::atomic::{AtomicBool, Ordering};
use super::settings;

static ACTIVE: AtomicBool = AtomicBool::new(false);

pub(super) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

pub(super) fn config() -> settings::Config {
    match settings::compact_desktop::load() {
        Ok(config) => config,
        Err(error) => {
            libdunit::println(&alloc::format!("[INSTALLED-DWM] configuration rejected: {} {}", error.field, error.reason));
            libdunit::exit(1)
        }
    }
}

#[cfg(not(feature = "private-viewer-fixture"))]
pub(super) fn start() -> ! {
    // All operations are existing capabilities; attempting this executable/arg
    // through ordinary spawn is an explicit denial, even if the seat is free.
    let display = libdunit::handle_display_acquire();
    let input = libdunit::handle_input_acquire();
    if display <= 0 || input <= 0 {
        libdunit::println(&alloc::format!("[INSTALLED-DWM] seat denied display={} input={}", display, input));
        libdunit::exit(1)
    }
    ACTIVE.store(true, Ordering::Relaxed);
    libdunit::println("[INSTALLED-DWM] exclusive display and input acquired");
    let _ = super::serve_two_clients(input as u32);
    libdunit::println("[INSTALLED-DWM] desktop stopped");
    libdunit::exit(1)
}
