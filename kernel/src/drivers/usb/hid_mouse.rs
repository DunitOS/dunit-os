//! USB HID Boot Mouse & Report-Descriptor Pointer (Mouse / Tablet) decoding.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidAxis {
    pub offset_bits: u16,
    pub size_bits: u8,
    pub logical_min: i32,
    pub logical_max: i32,
    pub relative: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidPointerLayout {
    pub report_id: Option<u8>,
    pub buttons_offset_bits: u16,
    pub buttons_count: u8,
    pub x: HidAxis,
    pub y: HidAxis,
    pub wheel: Option<HidAxis>,
    packet_len: usize,
}

impl HidPointerLayout {
    pub fn is_absolute(&self) -> bool {
        !self.x.relative && !self.y.relative
    }

    pub(crate) fn packet_len(&self) -> usize {
        self.packet_len
    }

    pub(crate) fn decode_complete_relative_packet(
        &self,
        packet: &[u8],
    ) -> Option<(i32, i32, u8, i32)> {
        if packet.len() < self.packet_len
            || self.report_id.is_some_and(|id| packet.first() != Some(&id))
            || !self.x.relative
            || !self.y.relative
        {
            return None;
        }
        Some(self.read_fields(packet))
    }

    fn read_fields(&self, packet: &[u8]) -> (i32, i32, u8, i32) {
        let buttons =
            read_bits_unsigned(packet, self.buttons_offset_bits, self.buttons_count.min(8)) as u8;
        let x = read_axis(packet, self.x);
        let y = read_axis(packet, self.y);
        let wheel = self.wheel.map_or(0, |axis| hid_wheel_to_native(read_axis(packet, axis)));
        (x, y, buttons, wheel)
    }
}

/// HID Wheel (Generic Desktop usage 0x38) is positive away from the
/// user (scroll up). Dunit pointer events use negative for up; normalize
/// here once, including I2C relative HID reports. PS/2 already uses the
/// native sign, and PTP gestures emit native deltas directly.
fn hid_wheel_to_native(delta: i32) -> i32 {
    delta.saturating_neg()
}

pub fn handle_boot_mouse_packet(packet: &[u8]) {
    if packet.len() < 3 {
        return;
    }

    let buttons = packet[0] & 0x07;
    let dx = packet[1] as i8 as i32;
    let dy = packet[2] as i8 as i32;
    let wheel = if packet.len() >= 4 {
        hid_wheel_to_native(packet[3] as i8 as i32)
    } else {
        0
    };

    crate::input::push_mouse_relative(dx, dy, buttons, wheel);
}

pub fn handle_hid_pointer_packet(layout: &HidPointerLayout, packet: &[u8]) {
    if let Some(expected_id) = layout.report_id {
        if packet.first().copied() != Some(expected_id) {
            return;
        }
    }

    let (raw_x, raw_y, buttons, wheel) = layout.read_fields(packet);

    if layout.is_absolute() {
        let (max_x, max_y) = crate::input::mouse_bounds();
        let sx = scale_axis(raw_x, layout.x.logical_min, layout.x.logical_max, max_x);
        let sy = scale_axis(raw_y, layout.y.logical_min, layout.y.logical_max, max_y);
        crate::input::push_mouse_absolute(sx, sy, buttons, wheel);
    } else {
        crate::input::push_mouse_relative(raw_x, raw_y, buttons, wheel);
    }
}

fn scale_axis(val: i32, lmin: i32, lmax: i32, screen_max: i32) -> i32 {
    if screen_max <= 0 || lmax <= lmin {
        return 0;
    }
    let clamped = val.clamp(lmin, lmax) as i64 - lmin as i64;
    let span = lmax as i64 - lmin as i64;
    ((clamped * screen_max as i64 + span / 2) / span) as i32
}

fn read_bits_unsigned(packet: &[u8], offset_bits: u16, size_bits: u8) -> u32 {
    if size_bits == 0 || size_bits > 32 {
        return 0;
    }
    let start = offset_bits as usize;
    let end = start + size_bits as usize;
    if end > packet.len() * 8 {
        return 0;
    }
    let mut val = 0u32;
    for bit in 0..size_bits as usize {
        let pos = start + bit;
        let byte = packet[pos / 8];
        if ((byte >> (pos % 8)) & 1) != 0 {
            val |= 1u32 << bit;
        }
    }
    val
}

fn read_axis(packet: &[u8], axis: HidAxis) -> i32 {
    let raw = read_bits_unsigned(packet, axis.offset_bits, axis.size_bits);
    if axis.logical_min < 0 && axis.size_bits > 0 && axis.size_bits < 32 {
        let sign_bit = 1u32 << (axis.size_bits - 1);
        if (raw & sign_bit) != 0 {
            let mask = !((1u32 << axis.size_bits) - 1);
            return (raw | mask) as i32;
        }
    }
    raw as i32
}

#[derive(Clone, Copy, Default)]
struct GlobalState {
    usage_page: u16,
    logical_min: i32,
    logical_max: i32,
    report_size: u8,
    report_count: u8,
    report_id: Option<u8>,
}

#[derive(Clone, Copy, Default)]
struct ReportPartial {
    active: bool,
    report_id: Option<u8>,
    bit_pos: u16,
    buttons_offset_bits: u16,
    buttons_count: u8,
    x: Option<HidAxis>,
    y: Option<HidAxis>,
    wheel: Option<HidAxis>,
}

pub fn parse_hid_pointer_report(desc: &[u8]) -> Option<HidPointerLayout> {
    parse_pointer_report(desc, false)
}

pub(crate) fn parse_hid_mouse_report(desc: &[u8]) -> Option<HidPointerLayout> {
    parse_pointer_report(desc, true)
}

fn parse_pointer_report(desc: &[u8], relative_mouse_only: bool) -> Option<HidPointerLayout> {
    let mut global = GlobalState::default();
    let mut stack = [GlobalState::default(); 4];
    let mut sp = 0usize;

    let mut usages = [0u32; 16];
    let mut usage_len = 0usize;
    let mut usage_min: Option<u32> = None;
    let mut usage_max: Option<u32> = None;
    let mut collection_depth = 0usize;
    let mut mouse_application = false;

    let mut reports = [ReportPartial::default(); 32];
    let mut i = 0usize;

    while i < desc.len() {
        let prefix = desc[i];
        if prefix == 0xFE {
            if i + 1 >= desc.len() {
                break;
            }
            let dlen = desc[i + 1] as usize;
            i = i.saturating_add(3 + dlen);
            continue;
        }
        let size = match prefix & 0x03 {
            0 => 0usize,
            1 => 1,
            2 => 2,
            _ => 4,
        };
        if i + 1 + size > desc.len() {
            break;
        }
        let data = &desc[i + 1..i + 1 + size];
        let uval = match size {
            1 => data[0] as u32,
            2 => u16::from_le_bytes([data[0], data[1]]) as u32,
            4 => u32::from_le_bytes([data[0], data[1], data[2], data[3]]),
            _ => 0,
        };
        let sval = match size {
            1 => data[0] as i8 as i32,
            2 => i16::from_le_bytes([data[0], data[1]]) as i32,
            4 => i32::from_le_bytes([data[0], data[1], data[2], data[3]]),
            _ => 0,
        };
        let item_type = (prefix >> 2) & 0x03;
        let tag = (prefix >> 4) & 0x0F;
        i += 1 + size;

        match item_type {
            1 => match tag {
                0 => global.usage_page = uval as u16,
                1 => global.logical_min = sval,
                2 => global.logical_max = sval,
                7 => global.report_size = (uval as u8).min(32),
                8 => global.report_id = Some(uval as u8),
                9 => global.report_count = uval as u8,
                10 => {
                    if sp < stack.len() {
                        stack[sp] = global;
                        sp += 1;
                    }
                }
                11 => {
                    if sp > 0 {
                        sp -= 1;
                        global = stack[sp];
                    }
                }
                _ => {}
            },
            2 => match tag {
                0 => {
                    let full = if size <= 2 {
                        ((global.usage_page as u32) << 16) | (uval & 0xFFFF)
                    } else {
                        uval
                    };
                    if usage_len < usages.len() {
                        usages[usage_len] = full;
                        usage_len += 1;
                    }
                }
                1 => {
                    usage_min = Some(if size <= 2 {
                        ((global.usage_page as u32) << 16) | (uval & 0xFFFF)
                    } else {
                        uval
                    });
                }
                2 => {
                    usage_max = Some(if size <= 2 {
                        ((global.usage_page as u32) << 16) | (uval & 0xFFFF)
                    } else {
                        uval
                    });
                }
                _ => {}
            },
            0 => {
                if tag == 10 {
                    collection_depth += 1;
                    if collection_depth == 1 {
                        mouse_application = uval == 1 && usage_len > 0 && usages[0] == 0x0001_0002;
                    }
                } else if tag == 12 {
                    collection_depth = collection_depth.saturating_sub(1);
                    if collection_depth == 0 {
                        mouse_application = false;
                    }
                }
                if tag == 8 {
                    if let Some(slot) = find_or_init_report_slot(&mut reports, global.report_id)
                        .and_then(|index| reports.get_mut(index))
                    {
                        let is_const = (uval & 1) != 0;
                        let is_var = (uval & 2) != 0;
                        let is_rel = (uval & 4) != 0;
                        let count = global.report_count as usize;
                        let bits = global.report_size as u16;
                        if !is_const
                            && is_var
                            && bits > 0
                            && bits <= 32
                            && (!relative_mouse_only || mouse_application)
                        {
                            for idx in 0..count {
                                let usage = if idx < usage_len {
                                    usages[idx]
                                } else if let (Some(umin), Some(umax)) = (usage_min, usage_max) {
                                    umin.saturating_add(idx as u32).min(umax)
                                } else if usage_len > 0 {
                                    usages[usage_len - 1]
                                } else {
                                    0
                                };
                                match usage {
                                    0x0001_0030 => {
                                        if slot.x.is_none() {
                                            slot.x = Some(HidAxis {
                                                offset_bits: slot.bit_pos,
                                                size_bits: bits as u8,
                                                logical_min: global.logical_min,
                                                logical_max: global.logical_max,
                                                relative: is_rel,
                                            });
                                        }
                                    }
                                    0x0001_0031 => {
                                        if slot.y.is_none() {
                                            slot.y = Some(HidAxis {
                                                offset_bits: slot.bit_pos,
                                                size_bits: bits as u8,
                                                logical_min: global.logical_min,
                                                logical_max: global.logical_max,
                                                relative: is_rel,
                                            });
                                        }
                                    }
                                    0x0001_0038 => {
                                        if slot.wheel.is_none() {
                                            slot.wheel = Some(HidAxis {
                                                offset_bits: slot.bit_pos,
                                                size_bits: bits as u8,
                                                logical_min: global.logical_min,
                                                logical_max: global.logical_max,
                                                relative: is_rel,
                                            });
                                        }
                                    }
                                    u if (u >> 16) == 0x0009 => {
                                        if bits == 1 {
                                            if slot.buttons_count == 0 && (u & 0xFFFF) == 1 {
                                                slot.buttons_offset_bits = slot.bit_pos;
                                                slot.buttons_count = 1;
                                            } else if slot.buttons_count > 0
                                                && slot.buttons_count < 8
                                                && slot.bit_pos
                                                    == slot.buttons_offset_bits
                                                        + slot.buttons_count as u16
                                            {
                                                slot.buttons_count += 1;
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                                slot.bit_pos = slot.bit_pos.saturating_add(bits);
                            }
                        } else {
                            slot.bit_pos = slot.bit_pos.saturating_add(bits * count as u16);
                        }
                    }
                }
                usage_len = 0;
                usage_min = None;
                usage_max = None;
            }
            _ => {}
        }
    }

    // Prefer an absolute pointer report when present, else any valid X/Y report.
    let mut fallback: Option<HidPointerLayout> = None;
    for r in reports.iter().filter(|r| r.active) {
        if let (Some(x), Some(y)) = (r.x, r.y) {
            if relative_mouse_only && !(x.relative && y.relative) {
                continue;
            }
            if !x.relative && x.logical_max <= x.logical_min {
                continue;
            }
            if !y.relative && y.logical_max <= y.logical_min {
                continue;
            }
            let layout = HidPointerLayout {
                report_id: r.report_id,
                buttons_offset_bits: r.buttons_offset_bits,
                buttons_count: r.buttons_count,
                x,
                y,
                wheel: r.wheel,
                packet_len: usize::from(r.bit_pos).div_ceil(8),
            };
            if layout.is_absolute() {
                return Some(layout);
            }
            if fallback.is_none() {
                fallback = Some(layout);
            }
        }
    }
    fallback
}

fn find_or_init_report_slot(reports: &mut [ReportPartial; 32], id: Option<u8>) -> Option<usize> {
    for (idx, r) in reports.iter().enumerate() {
        if r.active && r.report_id == id {
            return Some(idx);
        }
    }
    for (idx, r) in reports.iter_mut().enumerate() {
        if !r.active {
            r.active = true;
            r.report_id = id;
            r.bit_pos = if id.is_some() { 8 } else { 0 };
            return Some(idx);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_qemu_usb_tablet_descriptor_and_scales_axis() {
        // Standard QEMU USB Tablet HID report descriptor
        let desc = [
            0x05, 0x01, // Usage Page (Generic Desktop)
            0x09, 0x02, // Usage (Mouse)
            0xA1, 0x01, // Collection (Application)
            0x09, 0x01, // Usage (Pointer)
            0xA1, 0x00, // Collection (Physical)
            0x05, 0x09, // Usage Page (Button)
            0x19, 0x01, // Usage Minimum (1)
            0x29, 0x03, // Usage Maximum (3)
            0x15, 0x00, // Logical Minimum (0)
            0x25, 0x01, // Logical Maximum (1)
            0x95, 0x03, // Report Count (3)
            0x75, 0x01, // Report Size (1)
            0x81, 0x02, // Input (Data,Var,Abs)
            0x95, 0x01, // Report Count (1)
            0x75, 0x05, // Report Size (5)
            0x81, 0x01, // Input (Const)
            0x05, 0x01, // Usage Page (Generic Desktop)
            0x09, 0x30, // Usage (X)
            0x09, 0x31, // Usage (Y)
            0x15, 0x00, // Logical Minimum (0)
            0x26, 0xFF, 0x7F, // Logical Maximum (32767)
            0x75, 0x10, // Report Size (16)
            0x95, 0x02, // Report Count (2)
            0x81, 0x02, // Input (Data,Var,Abs)
            0x09, 0x38, // Usage (Wheel)
            0x15, 0x81, // Logical Minimum (-127)
            0x25, 0x7F, // Logical Maximum (127)
            0x75, 0x08, // Report Size (8)
            0x95, 0x01, // Report Count (1)
            0x81, 0x06, // Input (Data,Var,Rel)
            0xC0, // End Collection
            0xC0, // End Collection
        ];
        let layout = parse_hid_pointer_report(&desc).expect("parse tablet descriptor");
        assert!(layout.is_absolute());
        assert_eq!(layout.report_id, None);
        assert_eq!(layout.buttons_offset_bits, 0);
        assert_eq!(layout.buttons_count, 3);
        assert_eq!(layout.x.offset_bits, 8);
        assert_eq!(layout.x.size_bits, 16);
        assert_eq!(layout.x.logical_max, 32767);
        assert_eq!(layout.y.offset_bits, 24);
        assert_eq!(layout.y.size_bits, 16);
        assert_eq!(layout.wheel.unwrap().offset_bits, 40);
        assert_eq!(layout.read_fields(&[0, 0, 0, 0, 0, 1]).3, -1);
        assert_eq!(layout.read_fields(&[0, 0, 0, 0, 0, 0xff]).3, 1);
        assert_eq!(layout.read_fields(&[0, 0, 0, 0, 0, 0]).3, 0);
        assert_eq!(scale_axis(16384, 0, 32767, 1919), 960);
        assert_eq!(scale_axis(32767, 0, 32767, 1919), 1919);
    }

    #[test]
    fn hid_wheel_normalizes_direction_once_and_preserves_magnitude() {
        for (raw, native) in [(0, 0), (1, -1), (-1, 1), (24, -24), (-24, 24),
                              (127, -127), (-128, 128), (i32::MIN, i32::MAX)] {
            assert_eq!(hid_wheel_to_native(raw), native);
        }
    }

}
