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

pub(crate) fn init_persistent_storage() {
    #[cfg(feature = "boot-smoke-tests")]
    {
        // The clock is initialized here, so bulk smoke I/O can use elapsed
        // completion deadlines. Finish scratch writes before auto_mount.
        crate::fs::dunitfs::smoke_self_test();
        crate::storage::installer::installer_self_test();
    }
    nvme::init();
    if let Some(mut vfs) = crate::fs::vfs::get_vfs() {
        crate::fs::dunitfs::auto_mount(&mut vfs);
    }
}

pub(crate) fn probe_wifi_firmware() {
    wifi_gen2::probe_if_requested();
}
