pub mod ahci;
pub mod audio;
pub mod block;
pub mod display;
mod dma;
pub mod i2c;
pub(crate) mod i8042;
pub mod keyboard;
pub mod mouse;
pub mod net;
mod nvme;
pub mod pci;
pub mod registry;
pub mod usb;
pub mod virtio_blk;
pub mod virtio_rng;
pub(crate) mod virtio_keyboard;
mod wifi;
#[path = "wifi/gen2.rs"]
mod wifi_gen2;

/// Inventory labels belong to the wireless driver profiles, not generic PCI.
pub(crate) fn wifi_report_family(id: pci::WirelessIdentity) -> &'static str {
    wifi::report_family(id.vendor, id.device, id.subvendor, id.subdevice)
}

pub fn init() {
    registry::register("fb0", registry::DeviceClass::Framebuffer, "framebuffer");
    i8042::init();
    if i8042::allowed() {
        registry::register("kbd", registry::DeviceClass::Input, "ps2-keyboard");
        registry::register("mouse", registry::DeviceClass::Input, "ps2-mouse");
    } else {
        // Preserve the generic input device nodes for clients. Do not
        // advertise a PS/2 driver when firmware explicitly rules it out.
        registry::register("kbd", registry::DeviceClass::Input, "keyboard-queue");
        registry::register("mouse", registry::DeviceClass::Input, "pointer-queue");
    }
    pci::init();
    display::init();
    net::init();
    wifi::init();
    mouse::init();
    i2c::init();
    usb::init();
    block::init();
    ahci::init();
    virtio_blk::init();
    virtio_rng::init();
    virtio_keyboard::init();
}

pub(crate) fn init_persistent_storage(
    boot_identity: Option<crate::storage::boot_disk::BootGptIdentity>,
    session_console_available: bool,
) -> Option<crate::storage::installed_session::InstalledSession> {
    use crate::hal::{installed_root_mode, InstalledRootMode};

    let mode = installed_root_mode();
    #[cfg(feature = "boot-smoke-tests")]
    if mode == InstalledRootMode::Default {
        // The clock is initialized here, so bulk smoke I/O can use elapsed
        // completion deadlines. Finish scratch writes before auto_mount.
        crate::fs::dunitfs::smoke_self_test();
        crate::storage::installer::installer_self_test();
    }
    nvme::init();
    if matches!(mode, InstalledRootMode::LiveVolatile | InstalledRootMode::LiveTerminal) {
        crate::serial_write(if mode == InstalledRootMode::LiveTerminal {
            "[DUNIT-ROOT] live-terminal persist=volatile; no disk mount\r\n"
        } else { "[DUNIT-ROOT] live-volatile persist=volatile; no disk mount\r\n" });
        return None;
    }
    let candidate = report_boot_system_partition(boot_identity);
    match mode {
        InstalledRootMode::Default => {
            if let Some(mut vfs) = crate::fs::vfs::get_vfs() {
                crate::fs::dunitfs::auto_mount(&mut vfs);
            }
        }
        InstalledRootMode::Recovery => report_installed_root(Err("explicit-recovery")),
        InstalledRootMode::LiveVolatile | InstalledRootMode::LiveTerminal => unreachable!("handled without probing partitions"),
        InstalledRootMode::Installed => report_installed_root(
            candidate.map_err(|error| error.reason()).and_then(crate::fs::dunitfs::activate_installed),
        ),
        InstalledRootMode::SessionV1 | InstalledRootMode::DwmV1 => {
            use crate::storage::installed_session::{self, Launch};
            let launch = if mode == InstalledRootMode::DwmV1 { Launch::Dwm } else { Launch::Terminal };
            let activated = if session_console_available {
                candidate.map_err(|error| error.reason())
                    .and_then(|selected| installed_session::activate(selected, launch))
            } else if launch == Launch::Dwm {
                Err("session-dwm-framebuffer-unavailable")
            } else {
                Err("session-terminal-unavailable")
            };
            match activated {
                Ok(session) => {
                    crate::serial_write(if launch == Launch::Dwm {
                        "[DUNIT-ROOT] dwm-v1 system=read-only data=/persist tmp=volatile\r\n"
                    } else {
                        "[DUNIT-ROOT] session-v1 system=read-only data=/persist tmp=volatile\r\n"
                    });
                    return Some(session);
                }
                Err(reason) => report_installed_root(Err(reason)),
            }
        }
    }
    None
}

fn report_installed_root(result: Result<(), &'static str>) {
    match result {
        Ok(()) => crate::serial_write("[DUNIT-ROOT] installed system=read-only data=/persist tmp=volatile\r\n"),
        Err(reason) => {
            // The archive VFS was never replaced. Do not mount any candidate
            // /persist in this recovery mode, even on a different device.
            crate::serial_write("[DUNIT-ROOT] recovery persist=volatile reason=");
            crate::serial_write(reason);
            crate::serial_write("\r\n");
        }
    }
}

fn report_boot_system_partition(
    identity: Option<crate::storage::boot_disk::BootGptIdentity>,
) -> Result<crate::storage::boot_disk::SystemPartition, crate::storage::boot_disk::SelectionError> {
    use crate::{serial_write, storage::boot_disk, FmtBuf};

    let mut devices = [None; block::MAX_BLOCK_DEVICES];
    let count = block::snapshot(&mut devices);
    let mut line = FmtBuf::new();
    let candidate = boot_disk::select(identity, devices[..count].iter().flatten().copied());
    match &candidate {
        Ok(candidate) => {
            line.push_str("[BOOT-GPT] candidate device=");
            line.push_str(candidate.device.name);
            line.push_str(" partition=");
            line.push_u64(u64::from(candidate.partition.index));
            line.push_str(" start=");
            line.push_u64(candidate.partition.first_lba);
        }
        Err(error) => {
            line.push_str("[BOOT-GPT] unavailable reason=");
            line.push_str(error.reason());
        }
    }
    line.push_str("\r\n");
    serial_write(line.as_str());
    candidate
}

pub(crate) fn probe_wifi_firmware() {
    wifi_gen2::probe_if_requested();
}
