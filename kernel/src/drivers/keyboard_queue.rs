//! Keyboard queue records carry modifier and extension state at arrival.
const CAPACITY: usize = 64;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scancode {
    pub raw: u8,
    pub modifiers: u8,
    pub extended: bool,
}
impl Scancode {
    const EMPTY: Self = Self {
        raw: 0,
        modifiers: 0,
        extended: false,
    };
}
pub struct ScancodeQueue {
    buffer: [Scancode; CAPACITY],
    #[cfg(feature = "boot-smoke-tests")]
    queued_at: [u64; CAPACITY],
    read: usize,
    write: usize,
    ps2_modifiers: u8,
    usb_modifiers: u8,
    virtio_modifiers: u8,
    ps2_extended: bool,
}
impl ScancodeQueue {
    pub const fn new() -> Self {
        Self {
            buffer: [Scancode::EMPTY; CAPACITY],
            #[cfg(feature = "boot-smoke-tests")]
            queued_at: [0; CAPACITY],
            read: 0,
            write: 0,
            ps2_modifiers: 0,
            usb_modifiers: 0,
            virtio_modifiers: 0,
            ps2_extended: false,
        }
    }
    pub fn modifiers(&self) -> u8 {
        // Both physical sides contribute to each logical modifier. Releasing
        // one side must not clear the other still-held key.
        let held = self.ps2_modifiers | self.usb_modifiers | self.virtio_modifiers;
        u8::from(held & 0x03 != 0)
            | (u8::from(held & 0x0c != 0) << 1)
            | (u8::from(held & 0x30 != 0) << 2)
            | (u8::from(held & 0xc0 != 0) << 3)
    }
    pub fn push(&mut self, raw: u8) {
        if raw == 0xE0 {
            // Publish a complete pair so an intervening USB report cannot
            // split the PS/2 prefix and payload for legacy raw readers.
            self.ps2_extended = true;
            return;
        }
        let extended = core::mem::take(&mut self.ps2_extended);
        let mask = Self::modifier_bit(raw, extended);
        if raw & 0x80 == 0 {
            self.ps2_modifiers |= mask;
        } else {
            self.ps2_modifiers &= !mask;
        }
        self.enqueue(raw, extended);
    }

    pub fn push_usb_scancodes(&mut self, events: &[(u8, bool)]) {
        for &(raw, extended) in events {
            let mask = Self::modifier_bit(raw, extended);
            if raw & 0x80 == 0 {
                self.usb_modifiers |= mask;
            } else {
                self.usb_modifiers &= !mask;
            }
            self.enqueue(raw, extended);
        }
    }

    pub fn push_virtio_scancodes(&mut self, events: &[(u8, bool)]) {
        for &(raw, extended) in events {
            let mask = Self::modifier_bit(raw, extended);
            if raw & 0x80 == 0 {
                self.virtio_modifiers |= mask;
            } else {
                self.virtio_modifiers &= !mask;
            }
            self.enqueue(raw, extended);
        }
    }

    fn modifier_bit(raw: u8, extended: bool) -> u8 {
        // E0 distinguishes right Ctrl/Alt and both Super keys. PrintScreen's
        // E0-prefixed fake Shift is not a physical Shift transition.
        match (raw & 0x7f, extended) {
            (0x2a, false) => 1,
            (0x36, false) => 2,
            (0x1d, false) => 4,
            (0x1d, true) => 8,
            (0x38, false) => 16,
            (0x38, true) => 32,
            (0x5b, true) => 64,
            (0x5c, true) => 128,
            _ => 0,
        }
    }

    fn enqueue(&mut self, raw: u8, extended: bool) {
        let available = (CAPACITY + self.read - self.write - 1) % CAPACITY;
        if available < 1 + usize::from(extended) {
            #[cfg(feature = "boot-smoke-tests")]
            {
                if extended {
                    crate::process::pipeline_profile::KEYBOARD.dropped();
                }
                crate::process::pipeline_profile::KEYBOARD.dropped();
            }
            return;
        }
        if extended {
            self.push_record(0xE0, false);
        }
        self.push_record(raw, extended);
    }

    fn push_record(&mut self, raw: u8, extended: bool) {
        let next = (self.write + 1) % CAPACITY;
        #[cfg(feature = "boot-smoke-tests")]
        {
            let depth = (CAPACITY + next - self.read) % CAPACITY;
            self.queued_at[self.write] = crate::process::pipeline_profile::KEYBOARD.pushed(depth);
        }
        self.buffer[self.write] = Scancode {
            raw,
            modifiers: self.modifiers(),
            extended,
        };
        self.write = next;
    }
    pub fn pop(&mut self) -> Option<Scancode> {
        if self.is_empty() {
            return None;
        }
        let event = self.buffer[self.read];
        #[cfg(feature = "boot-smoke-tests")]
        crate::process::pipeline_profile::KEYBOARD.popped(self.queued_at[self.read]);
        self.read = (self.read + 1) % CAPACITY;
        Some(event)
    }
    pub fn is_empty(&self) -> bool {
        self.read == self.write
    }
    pub fn pop_event(&mut self) -> Option<Scancode> {
        while let Some(event) = self.pop() {
            if event.raw != 0xE0 {
                return Some(event);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;
    #[test]
    fn releasing_either_modifier_side_keeps_the_other_held() {
        let cases: &[(&[u8], &[u8], &[u8], &[u8], u8)] = &[
            (&[0x2a], &[0x36], &[0xaa], &[0xb6], 1),
            (&[0x1d], &[0xe0, 0x1d], &[0x9d], &[0xe0, 0x9d], 2),
            (&[0x38], &[0xe0, 0x38], &[0xb8], &[0xe0, 0xb8], 4),
            (
                &[0xe0, 0x5b],
                &[0xe0, 0x5c],
                &[0xe0, 0xdb],
                &[0xe0, 0xdc],
                8,
            ),
        ];
        for &(left, right, left_up, right_up, mask) in cases {
            for reverse in [false, true] {
                let mut q = ScancodeQueue::new();
                for &byte in left.iter().chain(right) {
                    q.push(byte);
                }
                let (first, second) = if reverse {
                    (right_up, left_up)
                } else {
                    (left_up, right_up)
                };
                for &byte in first {
                    q.push(byte);
                }
                assert_eq!(q.modifiers(), mask);
                q.push(0x1e);
                let key = core::iter::from_fn(|| q.pop_event()).last().unwrap();
                assert_eq!((key.raw, key.modifiers), (0x1e, mask));
                for &byte in second {
                    q.push(byte);
                }
                assert_eq!(q.modifiers(), 0);
            }
        }
    }
    #[test]
    fn repeated_makes_and_printscreen_fake_shifts_do_not_corrupt_physical_state() {
        let mut q = ScancodeQueue::new();
        for raw in [0xe0, 0x2a, 0xe0, 0xaa] {
            q.push(raw);
        }
        assert_eq!(q.modifiers(), 0);
        q.push(0x2a);
        q.push(0x2a); // typematic repeats are not additional physical holds
        for raw in [0xe0, 0x2a, 0xe0, 0xaa] {
            q.push(raw);
        }
        assert_eq!(q.modifiers(), 1);
        q.push(0xaa);
        assert_eq!(q.modifiers(), 0);
    }
    #[test]
    fn complete_shortcut_released_before_drain_keeps_press_modifiers() {
        let mut q = ScancodeQueue::new();
        for raw in [0xE0, 0x5B, 0x32, 0xB2, 0xE0, 0xDB] {
            q.push(raw);
        }
        assert_eq!(q.modifiers(), 0);
        let events: std::vec::Vec<_> = core::iter::from_fn(|| q.pop_event()).collect();
        assert_eq!(
            events
                .iter()
                .map(|e| (e.raw, e.modifiers))
                .collect::<std::vec::Vec<_>>(),
            [(0x5B, 8), (0x32, 8), (0xB2, 8), (0xDB, 0)]
        );
        assert!(events[0].extended && events[3].extended);
        assert!(!events[1].extended);
    }
    #[test]
    fn extension_survives_prefix_and_payload_in_separate_drains() {
        let mut q = ScancodeQueue::new();
        q.push(0xE0);
        assert_eq!(q.pop_event(), None);
        q.push(0x4B);
        assert_eq!(
            q.pop_event(),
            Some(Scancode {
                raw: 0x4B,
                modifiers: 0,
                extended: true
            })
        );
        q.push(0x1E);
        assert!(!q.pop_event().unwrap().extended);
    }
    #[test]
    fn snapshots_follow_shift_ctrl_and_alt_transitions_in_fifo_order() {
        let mut q = ScancodeQueue::new();
        for raw in [0x2A, 0x1D, 0x38, 0x1E, 0xAA, 0x9D, 0xB8] {
            q.push(raw);
        }
        assert_eq!(q.modifiers(), 0);
        let masks: std::vec::Vec<_> = core::iter::from_fn(|| q.pop())
            .map(|e| e.modifiers)
            .collect();
        assert_eq!(masks, [1, 3, 7, 7, 6, 4, 0]);
    }
    #[test]
    fn ring_wrap_and_overflow_preserve_raw_order_and_live_state() {
        let mut q = ScancodeQueue::new();
        for _ in 0..CAPACITY * 3 {
            q.push(0x1E);
            assert_eq!(q.pop().unwrap().raw, 0x1E);
        }
        for _ in 0..CAPACITY - 1 {
            q.push(0x1E);
        }
        q.push(0x2A); // dropped record still updates the physical key state
        assert_eq!(q.modifiers(), 1);
        for _ in 0..CAPACITY - 1 {
            assert_eq!(q.pop().unwrap().raw, 0x1E);
        }
        assert_eq!(q.pop(), None);
        q.push(0xAA);
        assert_eq!(q.pop().unwrap().modifiers, 0);
    }

    #[test]
    fn usb_events_keep_a_pending_ps2_extended_key_together() {
        let mut q = ScancodeQueue::new();
        q.push(0xE0);
        q.push_usb_scancodes(&[(0x1E, false), (0x4D, true)]);
        q.push(0x4B);
        let events: Vec<_> = core::iter::from_fn(|| q.pop()).collect();
        assert_eq!(
            events.iter().map(|e| (e.raw, e.extended)).collect::<Vec<_>>(),
            [(0x1E, false), (0xE0, false), (0x4D, true), (0xE0, false), (0x4B, true)]
        );
    }

    #[test]
    fn releasing_one_keyboard_keeps_other_modifier_holds() {
        for usb_releases_first in [false, true] {
            let mut q = ScancodeQueue::new();
            q.push(0x2A);
            q.push_usb_scancodes(&[(0x2A, false)]);
            if usb_releases_first {
                q.push_usb_scancodes(&[(0xAA, false)]);
                q.push(0x1E);
                q.push(0xAA);
            } else {
                q.push(0xAA);
                q.push(0x1E);
                q.push_usb_scancodes(&[(0xAA, false)]);
            }
            q.push(0x1E);
            let letters: Vec<_> = core::iter::from_fn(|| q.pop_event())
                .filter(|event| event.raw == 0x1E)
                .map(|event| event.modifiers)
                .collect();
            assert_eq!(letters, [1, 0]);
        }
    }

    #[test]
    fn overflow_drops_an_extended_pair_without_leaving_an_orphan_prefix() {
        let mut q = ScancodeQueue::new();
        for _ in 0..CAPACITY - 2 {
            q.push(0x1E);
        }
        q.push_usb_scancodes(&[(0x1D, true)]);
        assert_eq!(q.modifiers(), 2); // Dropped records still update live state.
        q.push(0x30);
        let raw: Vec<_> = core::iter::from_fn(|| q.pop()).map(|event| event.raw).collect();
        assert_eq!(raw.len(), CAPACITY - 1);
        assert!(!raw.contains(&0xE0));
        assert_eq!(raw.last(), Some(&0x30));
    }
    #[test]
    fn virtio_source_release_preserves_usb_and_ps2_and_prefix_order() {
        let mut q = ScancodeQueue::new();
        q.push(0x2a);
        q.push_usb_scancodes(&[(0x1d, false)]);
        q.push(0xe0);
        q.push_virtio_scancodes(&[(0x2a, false), (0x38, true), (0xaa, false), (0xb8, true)]);
        q.push(0x4b);
        assert_eq!(q.modifiers(), 3);
        let out: Vec<_> = core::iter::from_fn(||q.pop_event()).map(|e|(e.raw,e.modifiers,e.extended)).collect();
        assert_eq!(out,[(0x2a,1,false),(0x1d,3,false),(0x2a,3,false),(0x38,7,true),(0xaa,7,false),(0xb8,3,true),(0x4b,3,true)]);
        q.push(0xaa);
        q.push_usb_scancodes(&[(0x9d,false)]);
        assert_eq!(q.modifiers(),0);
    }

}
