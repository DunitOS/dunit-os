//! Translate HID boot-keyboard reports into Set 1 key transitions.

use crate::drivers::keyboard::push_usb_scancodes;

pub(super) const BOOT_KEYBOARD_REPORT_LEN: usize = 8;
const KEY_SLOTS: usize = BOOT_KEYBOARD_REPORT_LEN - 2;
const MAX_TRANSITIONS: usize = KEY_SLOTS * 2 + MODIFIERS.len();

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    make: u8,
    extended: bool,
}

impl Key {
    const fn plain(make: u8) -> Self {
        Self {
            make,
            extended: false,
        }
    }

    const fn extended(make: u8) -> Self {
        Self {
            make,
            extended: true,
        }
    }

    fn transition(self, pressed: bool) -> (u8, bool) {
        (self.make | (u8::from(!pressed) << 7), self.extended)
    }
}

// HID modifier bitmap order (left Ctrl/Shift/Alt/GUI, then right).
const MODIFIERS: [Key; 8] = [
    Key::plain(0x1d),
    Key::plain(0x2a),
    Key::plain(0x38),
    Key::extended(0x5b),
    Key::extended(0x1d),
    Key::plain(0x36),
    Key::extended(0x38),
    Key::extended(0x5c),
];

pub(super) struct BootKeyboard {
    modifiers: u8,
    keys: [Option<Key>; KEY_SLOTS],
}

impl BootKeyboard {
    pub const fn new() -> Self {
        Self {
            modifiers: 0,
            keys: [None; KEY_SLOTS],
        }
    }

    pub fn handle_report(&mut self, report: &[u8]) {
        self.update(report, push_usb_scancodes);
    }

    pub fn release_all(&mut self) {
        self.handle_report(&[0; BOOT_KEYBOARD_REPORT_LEN]);
    }

    fn update(&mut self, report: &[u8], push: impl FnOnce(&[(u8, bool)])) {
        let Ok(report) = <&[u8; BOOT_KEYBOARD_REPORT_LEN]>::try_from(report) else {
            return;
        };
        let modifiers = report[0];
        let usages = &report[2..];
        let keys = if usages.iter().any(|usage| matches!(usage, 1..=3)) {
            // Rollover and error usages replace key slots, but the independent
            // modifier bitmap still describes individual modifier holds.
            self.keys
        } else {
            let mut keys = [None; KEY_SLOTS];
            for (index, &usage) in usages.iter().enumerate() {
                if let Some(key) = usage_key(usage) {
                    if !keys[..index].contains(&Some(key)) {
                        keys[index] = Some(key);
                    }
                }
            }
            keys
        };

        let mut events = [(0, false); MAX_TRANSITIONS];
        let mut len = 0;
        let mut emit = |key: Key, pressed| {
            events[len] = key.transition(pressed);
            len += 1;
        };

        // Release old keys with their old modifier state. Apply the new
        // modifier state before pressing keys from the same report.
        for &key in self.keys.iter().flatten() {
            if !keys.contains(&Some(key)) {
                emit(key, false);
            }
        }
        let changed_modifiers = self.modifiers ^ modifiers;
        for (bit, key) in MODIFIERS.into_iter().enumerate() {
            let mask = 1 << bit;
            if changed_modifiers & mask != 0 {
                emit(key, modifiers & mask != 0);
            }
        }
        for &key in keys.iter().flatten() {
            if !self.keys.contains(&Some(key)) {
                emit(key, true);
            }
        }

        self.keys = keys;
        self.modifiers = modifiers;
        if len != 0 {
            push(&events[..len]);
        }
    }
}

fn usage_key(usage: u8) -> Option<Key> {
    const LETTERS: [u8; 26] = [
        0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18,
        0x19, 0x10, 0x13, 0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c,
    ];
    const NAVIGATION: [u8; 10] = [0x52, 0x47, 0x49, 0x53, 0x4f, 0x51, 0x4d, 0x4b, 0x50, 0x48];
    const KEYPAD_DIGITS: [u8; 10] = [0x4f, 0x50, 0x51, 0x4b, 0x4c, 0x4d, 0x47, 0x48, 0x49, 0x52];

    let make = match usage {
        0x04..=0x1d => LETTERS[usize::from(usage - 0x04)],
        0x1e..=0x27 => usage - 0x1c,
        0x28 => 0x1c, // Enter
        0x29 => 0x01,
        0x2a => 0x0e,
        0x2b => 0x0f,
        0x2c => 0x39,
        0x2d => 0x0c,
        0x2e => 0x0d,
        0x2f => 0x1a,
        0x30 => 0x1b,
        0x31 | 0x32 => 0x2b, // ANSI backslash or the non-US key at the same position.
        0x33 => 0x27,
        0x34 => 0x28,
        0x35 => 0x29,
        0x36 => 0x33,
        0x37 => 0x34,
        0x38 => 0x35,
        0x39 => 0x3a, // Caps Lock to F12.
        0x3a..=0x43 => usage + 1,
        0x44 => 0x57,
        0x45 => 0x58,
        0x46 => return Some(Key::extended(0x37)), // Actual Print Screen transition.
        0x47 => 0x46,
        // Pause needs an E1 sequence the queue does not decode.
        0x49..=0x52 => return Some(Key::extended(NAVIGATION[usize::from(usage - 0x49)])),
        0x53 => 0x45, // Num Lock and keypad.
        0x54 => return Some(Key::extended(0x35)),
        0x55 => 0x37,
        0x56 => 0x4a,
        0x57 => 0x4e,
        0x58 => return Some(Key::extended(0x1c)),
        0x59..=0x62 => KEYPAD_DIGITS[usize::from(usage - 0x59)],
        0x63 => 0x53,
        0x64 => 0x56,                             // ISO key next to left Shift.
        0x65 => return Some(Key::extended(0x5d)), // Application menu.
        _ => return None,
    };
    Some(Key::plain(make))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    fn events(keyboard: &mut BootKeyboard, report: &[u8]) -> Vec<(u8, bool)> {
        let mut events = Vec::new();
        keyboard.update(report, |batch| events.extend_from_slice(batch));
        events
    }

    #[test]
    fn shortcuts_release_old_key_before_changing_modifiers_and_make_new_key_after() {
        let mut keyboard = BootKeyboard::new();
        assert_eq!(
            events(&mut keyboard, &[0x10, 0, 0x06, 0, 0, 0, 0, 0]),
            [(0x1d, true), (0x2e, false)] // Right Ctrl + C.
        );
        assert_eq!(
            events(&mut keyboard, &[0x08, 0, 0x2c, 0, 0, 0, 0, 0]),
            [(0xae, false), (0x5b, true), (0x9d, true), (0x39, false)] // Left Super + Space.
        );
        assert_eq!(
            events(&mut keyboard, &[0; 8]),
            [(0xb9, false), (0xdb, true)]
        );
    }

    #[test]
    fn maps_all_modifier_sides() {
        let mut keyboard = BootKeyboard::new();
        assert_eq!(
            events(&mut keyboard, &[0xff, 0, 0, 0, 0, 0, 0, 0]),
            [
                (0x1d, false),
                (0x2a, false),
                (0x38, false),
                (0x5b, true),
                (0x1d, true),
                (0x36, false),
                (0x38, true),
                (0x5c, true)
            ]
        );
        assert_eq!(
            events(&mut keyboard, &[0; 8]),
            [
                (0x9d, false),
                (0xaa, false),
                (0xb8, false),
                (0xdb, true),
                (0x9d, true),
                (0xb6, false),
                (0xb8, true),
                (0xdc, true)
            ]
        );
    }

    #[test]
    fn reordering_duplicate_slots_and_equivalent_usages_do_not_repeat() {
        let mut keyboard = BootKeyboard::new();
        assert_eq!(
            events(&mut keyboard, &[0, 0, 0x04, 0x31, 0x04, 0, 0, 0]),
            [(0x1e, false), (0x2b, false)]
        );
        let reordered = [0, 0, 0x32, 0, 0x04, 0x31, 0, 0];
        assert!(events(&mut keyboard, &reordered).is_empty());
        assert!(events(&mut keyboard, &reordered).is_empty());
        assert_eq!(
            events(&mut keyboard, &[0; 8]),
            [(0xab, false), (0x9e, false)]
        );
    }

    #[test]
    fn maps_navigation_function_keys_and_common_extended_keys() {
        let mut keyboard = BootKeyboard::new();
        assert_eq!(
            events(&mut keyboard, &[0, 0, 0x50, 0x4c, 0x45, 0x54, 0x58, 0x46]),
            [
                (0x4b, true),
                (0x53, true),
                (0x58, false),
                (0x35, true),
                (0x1c, true),
                (0x37, true)
            ]
        );
        assert_eq!(
            events(&mut keyboard, &[0, 0, 0x48, 0xff, 0, 0, 0, 0]),
            [
                (0xcb, true),
                (0xd3, true),
                (0xd8, false),
                (0xb5, true),
                (0x9c, true),
                (0xb7, true)
            ]
        );
    }

    #[test]
    fn incomplete_reports_and_rollover_preserve_keys_until_a_valid_report() {
        let mut keyboard = BootKeyboard::new();
        assert_eq!(
            events(&mut keyboard, &[2, 0, 0x04, 0, 0, 0, 0, 0]),
            [(0x2a, false), (0x1e, false)]
        );
        assert!(events(&mut keyboard, &[0; 7]).is_empty());
        assert!(events(&mut keyboard, &[0; 9]).is_empty());
        assert_eq!(
            events(&mut keyboard, &[0, 0, 1, 1, 1, 1, 1, 1]),
            [(0xaa, false)]
        );
        for error in [2, 3] {
            assert!(events(&mut keyboard, &[0, 0, error, 0x05, 0, 0, 0, 0]).is_empty());
        }
        assert_eq!(
            events(&mut keyboard, &[0, 0, 0x05, 0, 0, 0, 0, 0]),
            [(0x9e, false), (0x30, false)]
        );
        assert_eq!(events(&mut keyboard, &[0; 8]), [(0xb0, false)]);
    }

    #[test]
    fn disjoint_six_key_reports_can_change_every_modifier_in_the_same_batch() {
        let mut keyboard = BootKeyboard::new();
        assert_eq!(events(&mut keyboard, &[0, 0, 4, 5, 6, 7, 8, 9]).len(), 6);
        let batch = events(&mut keyboard, &[0xff, 0, 10, 11, 12, 13, 14, 15]);
        assert_eq!(batch.len(), MAX_TRANSITIONS);
        assert!(batch[..KEY_SLOTS].iter().all(|&(raw, _)| raw & 0x80 != 0));
        assert!(batch[KEY_SLOTS..].iter().all(|&(raw, _)| raw & 0x80 == 0));
    }
}
