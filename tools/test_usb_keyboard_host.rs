#[path = "../kernel/src/drivers/keyboard_queue.rs"]
mod keyboard_queue;
#[path = "../kernel/src/drivers/usb/hid_keyboard.rs"]
mod hid_keyboard;

mod drivers {
    pub mod keyboard {
        use crate::keyboard_queue::ScancodeQueue;
        use std::sync::Mutex;

        pub(crate) static QUEUE: Mutex<ScancodeQueue> = Mutex::new(ScancodeQueue::new());

        pub(crate) fn push_usb_scancodes(events: &[(u8, bool)]) {
            QUEUE.lock().unwrap().push_usb_scancodes(events);
        }
    }
}

#[test]
fn disconnected_keyboard_releases_its_keys_without_clearing_ps2_modifiers() {
    use drivers::keyboard::QUEUE;
    use hid_keyboard::BootKeyboard;

    let mut keyboard = BootKeyboard::new();
    QUEUE.lock().unwrap().push(0x2A);
    keyboard.handle_report(&[0x02, 0, 0x04, 0, 0, 0, 0, 0]);
    keyboard.release_all();
    let mut queue = QUEUE.lock().unwrap();
    let events: Vec<_> = core::iter::from_fn(|| queue.pop_event())
        .map(|event| (event.raw, event.modifiers))
        .collect();
    assert_eq!(events, [(0x2A, 1), (0x2A, 1), (0x1E, 1), (0x9E, 1), (0xAA, 1)]);
    queue.push(0xAA);
    assert_eq!(queue.modifiers(), 0);
}
