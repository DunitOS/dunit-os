use crate::serial_write;

mod hid_keyboard;
pub mod hid_mouse;
pub mod xhci;

pub fn init() {
    serial_write("[USB] initializing xHCI host controllers\r\n");
    xhci::init();
}
