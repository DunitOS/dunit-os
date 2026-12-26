//! VirtIO 1.2 input event decoding for the existing Set-1 keyboard queue.
//! No device access or keyboard authority: only checked event framing and
//! conversions of the EV_KEY subset representable by the current seat ABI.

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const SYN_REPORT: u16 = 0;
const SYN_DROPPED: u16 = 3;
const MAX_KEY: usize = 128;
const MAX_FRAME: usize = 32;

pub(super) fn keyboard_capabilities(bits: &[u8]) -> bool {
    // Distinguish a normal keyboard from modern VirtIO mouse/tablet/switch
    // devices sharing the same PCI ID. Never treat a button-only bitmap as
    // a keyboard. This deliberately does not require optional function keys.
    [1usize, 2, 28, 30, 42, 44, 57].into_iter().all(|key| {
        bits.get(key / 8).is_some_and(|byte| byte & (1 << (key % 8)) != 0)
    })
}

/// Linux evdev keycodes in the Set-1-compatible range and explicitly mapped
/// extended keys. Unrepresentable keys (Pause, PrintScreen, media) are ignored.
fn key(code: u16) -> Option<(u8, bool)> {
    Some(match code {
        1..=83 | 86..=88 => (code as u8, false),
        96 => (0x1c, true), // keypad Enter
        97 => (0x1d, true), // right Ctrl
        98 => (0x35, true), // keypad slash
        100 => (0x38, true), // right Alt
        102 => (0x47, true), // Home
        103 => (0x48, true), // Up
        104 => (0x49, true), // PageUp
        105 => (0x4b, true), // Left
        106 => (0x4d, true), // Right
        107 => (0x4f, true), // End
        108 => (0x50, true), // Down
        109 => (0x51, true), // PageDown
        110 => (0x52, true), // Insert
        111 => (0x53, true), // Delete
        125 => (0x5b, true), // left Super
        126 => (0x5c, true), // right Super
        127 => (0x5d, true), // Menu
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Event {
    kind: u16,
    code: u16,
    value: u32,
}
impl Event {
    pub(super) fn decode(bytes: [u8; 8]) -> Self {
        Self {
            kind: u16::from_le_bytes([bytes[0], bytes[1]]),
            code: u16::from_le_bytes([bytes[2], bytes[3]]),
            value: u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Error { Dropped, FrameTooLarge, InvalidValue }

pub(super) struct Keys {
    /// EV_KEY records are committed only at SYN_REPORT. A partial batch or
    /// dropped sync cannot advertise modifier presses the seat never saw.
    pending: [Event; MAX_FRAME],
    pending_len: usize,
    held: [bool; MAX_KEY],
}
impl Keys {
    pub(super) const fn new() -> Self {
        Self { pending: [Event { kind: 0, code: 0, value: 0 }; MAX_FRAME], pending_len: 0, held: [false; MAX_KEY] }
    }
    pub(super) fn event(&mut self, e: Event, mut emit: impl FnMut(&[(u8, bool)])) -> Result<(), Error> {
        if e.kind == EV_SYN && e.code == SYN_DROPPED {
            return Err(Error::Dropped);
        }
        if e.kind == EV_SYN && e.code == SYN_REPORT {
            let mut out = [(0u8, false); MAX_FRAME];
            let mut count = 0;
            for e in self.pending[..self.pending_len].iter().copied() {
                let (raw, extended) = key(e.code).expect("valid pending key");
                let held = &mut self.held[e.code as usize];
                match e.value {
                    0 if *held => { *held = false; out[count] = (raw | 0x80, extended); }
                    1 => { *held = true; out[count] = (raw, extended); }
                    2 if *held => { out[count] = (raw, extended); }
                    _ => continue, // no synthetic key from repeated release or repeat without press
                }
                count += 1;
            }
            self.pending_len = 0;
            if count > 0 { emit(&out[..count]); }
            return Ok(());
        }
        if e.kind != EV_KEY || key(e.code).is_none() {
            return Ok(()); // EV_MSC and unknown/unrepresentable events are not keys
        }
        if e.value > 2 { return Err(Error::InvalidValue); }
        if self.pending_len == MAX_FRAME { return Err(Error::FrameTooLarge); }
        self.pending[self.pending_len] = e;
        self.pending_len += 1;
        Ok(())
    }
    pub(super) fn release_all(&mut self, mut emit: impl FnMut(&[(u8, bool)])) {
        self.pending_len = 0;
        let mut out = [(0u8, false); MAX_KEY];
        let mut count = 0;
        for (code, held) in self.held.iter_mut().enumerate() {
            if core::mem::take(held) {
                if let Some((raw, extended)) = key(code as u16) {
                    out[count] = (raw | 0x80, extended);
                    count += 1;
                }
            }
        }
        if count > 0 { emit(&out[..count]); }
    }
    #[cfg(test)]
    pub(super) fn held(&self, code: usize) -> bool { self.held[code] }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(kind: u16, code: u16, value: u32) -> Event {
        Event {kind, code, value}
    }
    #[test]
    fn only_a_keyboard_bitmap_is_accepted() {
        let mut bits = [0u8; 128];
        bits[272/8] = 1; // BTN_LEFT
        assert!(!keyboard_capabilities(&bits));
        assert!(!keyboard_capabilities(&[]));
        for code in [1,2,28,30,42,44,57] { bits[code/8] |= 1 << (code%8); }
        assert!(keyboard_capabilities(&bits[..8]));
        assert!(!keyboard_capabilities(&bits[..7]));
    }
    #[test]
    fn little_endian_evdev_and_frame_boundary() {
        let mut keys = Keys::new(); let mut out = Vec::new();
        keys.event(Event::decode([1,0,42,0,1,0,0,0]), |e|out.extend_from_slice(e)).unwrap();
        keys.event(event(EV_KEY,30,1),|e|out.extend_from_slice(e)).unwrap();
        assert!(out.is_empty()); assert!(!keys.held(42));
        keys.event(event(EV_SYN,SYN_REPORT,0),|e|out.extend_from_slice(e)).unwrap();
        assert_eq!(out,[(0x2a,false),(0x1e,false)]); assert!(keys.held(42));
        keys.event(event(EV_KEY,30,2),|e|out.extend_from_slice(e)).unwrap();
        keys.event(event(EV_KEY,30,0),|e|out.extend_from_slice(e)).unwrap();
        keys.event(event(EV_KEY,42,0),|e|out.extend_from_slice(e)).unwrap();
        keys.event(event(EV_SYN,SYN_REPORT,0),|e|out.extend_from_slice(e)).unwrap();
        assert_eq!(&out[2..],[(0x1e,false),(0x9e,false),(0xaa,false)]);
        assert!(!keys.held(42));
    }
    #[test]
    fn extended_and_unknown_and_duplicate_release() {
        let mut keys=Keys::new(); let mut out=Vec::new();
        for e in [event(EV_KEY,103,1),event(EV_KEY,103,0),event(EV_KEY,103,0),event(EV_KEY,97,2),event(EV_KEY,272,1),event(4,4,0),event(EV_SYN,0,0)] { keys.event(e,|r|out.extend_from_slice(r)).unwrap(); }
        assert_eq!(out,[(0x48,true),(0xc8,true)]);
    }
    #[test]
    fn loss_invalid_and_overflow_never_commit_partial_input() {
        let mut k=Keys::new(); let mut out=Vec::new();
        k.event(event(EV_KEY,97,1),|r|out.extend_from_slice(r)).unwrap();
        k.event(event(EV_SYN,0,0),|r|out.extend_from_slice(r)).unwrap();
        k.event(event(EV_KEY,42,1),|r|out.extend_from_slice(r)).unwrap();
        assert_eq!(k.event(event(EV_SYN,SYN_DROPPED,0),|r|out.extend_from_slice(r)),Err(Error::Dropped));
        k.release_all(|r|out.extend_from_slice(r));
        assert_eq!(out,[(0x1d,true),(0x9d,true)]);
        assert_eq!(k.event(event(EV_KEY,30,3), |_|panic!()),Err(Error::InvalidValue));
        for _ in 0..MAX_FRAME { k.event(event(EV_KEY,30,1), |_|panic!()).unwrap(); }
        assert_eq!(k.event(event(EV_KEY,30,1), |_|panic!()),Err(Error::FrameTooLarge));
        k.release_all(|_|panic!()); assert!(!k.held(30));
    }
}
