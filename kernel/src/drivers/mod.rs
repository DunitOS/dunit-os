pub mod ahci;
pub mod audio;
pub mod block;
pub mod display;
mod dma;
pub mod i2c;
pub mod keyboard;
pub mod mouse;
pub mod net;
mod nvme;
pub mod pci;
pub mod registry;
pub mod usb;
pub mod virtio_blk;
pub mod virtio_rng;
mod wifi;
#[path = "wifi/gen2.rs"]
mod wifi_gen2;

pub fn init() {
    registry::register("fb0", registry::DeviceClass::Framebuffer, "framebuffer");
    registry::register("kbd", registry::DeviceClass::Input, "ps2-keyboard");
    registry::register("mouse", registry::DeviceClass::Input, "ps2-mouse");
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
}

pub(crate) fn init_persistent_storage(
    boot_identity: Option<crate::storage::boot_disk::BootGptIdentity>,
) {
    #[cfg(feature = "boot-smoke-tests")]
    {
        // The clock is initialized here, so bulk smoke I/O can use elapsed
        // completion deadlines. Finish scratch writes before auto_mount.
        crate::fs::dunitfs::smoke_self_test();
        crate::storage::installer::installer_self_test();
    }
    nvme::init();
    report_boot_system_partition(boot_identity);
    if let Some(mut vfs) = crate::fs::vfs::get_vfs() {
        crate::fs::dunitfs::auto_mount(&mut vfs);
    }
}

fn report_boot_system_partition(identity: Option<crate::storage::boot_disk::BootGptIdentity>) {
    use crate::{serial_write, storage::boot_disk, FmtBuf};

    let mut devices = [None; block::MAX_BLOCK_DEVICES];
    let count = block::snapshot(&mut devices);
    let mut line = FmtBuf::new();
    match boot_disk::select(identity, devices[..count].iter().flatten().copied()) {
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
}

pub(crate) fn probe_wifi_firmware() {
    wifi_gen2::probe_if_requested();
}
