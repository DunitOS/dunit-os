//! Exercise the real boot gate and PIC mask computation without any port I/O.
mod acpi {
    use std::sync::Mutex;
    pub static FIRMWARE: Mutex<Option<bool>> = Mutex::new(None);
    pub fn i8042_present() -> Option<bool> { *FIRMWARE.lock().unwrap() }
}
fn serial_write(_: &str) {}

#[path = "../src/drivers/i8042.rs"]
mod i8042;

#[test]
fn legacy_io_is_closed_before_discovery_and_follows_firmware_or_legacy_fallback() {
    assert!(!i8042::allowed());
    for (reported, allowed) in [(None, true), (Some(true), true), (Some(false), false)] {
        *acpi::FIRMWARE.lock().unwrap() = reported;
        i8042::init();
        assert_eq!(i8042::allowed(), allowed);
    }
}

#[test]
fn pic_masks_keep_pit_and_cascade_and_only_mask_legacy_input_as_requested() {
    for (pit_masked, legacy, expected) in [
        (false, true, (0xf8, 0xef)), (true, true, (0xf9, 0xef)),
        (false, false, (0xfa, 0xff)), (true, false, (0xfb, 0xff)),
    ] {
        let masks = i8042::pic_masks(pit_masked, legacy);
        assert_eq!(masks, expected);
        assert_eq!(masks.0 & 4, 0, "PIC cascade stays available");
    }
}
