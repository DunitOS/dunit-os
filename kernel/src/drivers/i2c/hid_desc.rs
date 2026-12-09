//! Microsoft HID-over-I2C v1.0 descriptor, Precision Touchpad parser, and PTP-to-relative tracker.

use alloc::vec::Vec;

pub const I2C_HID_DESC_LEN: u16 = 0x001E;
pub const I2C_HID_BCD_VERSION: u16 = 0x0100;
pub const MAX_INPUT_REPORT_BYTES: usize = 512;
const MAX_PAYLOAD_BITS: usize = (MAX_INPUT_REPORT_BYTES - 2) * 8;
const MAX_CONTACT_SLOTS: usize = 10;
const TOUCHPAD_APPLICATION: (u32, u32) = (0x000D_0005, 1);
const FINGER_COLLECTION: (u32, u32) = (0x000D_0022, 2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct I2cHidDescriptor {
    pub hid_desc_len: u16,
    pub bcd_version: u16,
    pub report_desc_len: u16,
    pub report_desc_reg: u16,
    pub input_reg: u16,
    pub max_input_len: u16,
    pub output_reg: u16,
    pub max_output_len: u16,
    pub cmd_reg: u16,
    pub data_reg: u16,
    pub vendor_id: u16,
    pub product_id: u16,
    pub version_id: u16,
}

impl I2cHidDescriptor {
    pub fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() < 30 {
            return None;
        }
        let u16_at = |off: usize| u16::from_le_bytes([raw[off], raw[off + 1]]);
        let desc = Self {
            hid_desc_len: u16_at(0),
            bcd_version: u16_at(2),
            report_desc_len: u16_at(4),
            report_desc_reg: u16_at(6),
            input_reg: u16_at(8),
            max_input_len: u16_at(10),
            output_reg: u16_at(12),
            max_output_len: u16_at(14),
            cmd_reg: u16_at(16),
            data_reg: u16_at(18),
            vendor_id: u16_at(20),
            product_id: u16_at(22),
            version_id: u16_at(24),
        };
        if desc.hid_desc_len != I2C_HID_DESC_LEN || desc.bcd_version != I2C_HID_BCD_VERSION {
            return None;
        }
        if !(12..=4096).contains(&desc.report_desc_len)
            || !(4..=MAX_INPUT_REPORT_BYTES).contains(&usize::from(desc.max_input_len))
        {
            return None;
        }
        if desc.vendor_id == 0 && desc.product_id == 0 {
            return None;
        }
        Some(desc)
    }

    pub fn set_power_cmd(&self, on: bool) -> [u8; 4] {
        let reg = self.cmd_reg.to_le_bytes();
        let power = if on { 0x00 } else { 0x01 };
        [reg[0], reg[1], power, 0x08]
    }

    pub fn reset_cmd(&self) -> [u8; 4] {
        let reg = self.cmd_reg.to_le_bytes();
        [reg[0], reg[1], 0x00, 0x01]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct HidField {
    pub bit_offset: u16,
    pub size_bits: u8,
    pub logical_min: i64,
    pub logical_max: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct PtpContactSlot {
    pub tip_switch: Option<HidField>,
    pub confidence: Option<HidField>,
    pub contact_id: Option<HidField>,
    pub x: Option<HidField>,
    pub y: Option<HidField>,
}

impl PtpContactSlot {
    fn is_valid(&self) -> bool {
        self.tip_switch.is_some()
            && self
                .x
                .is_some_and(|axis| axis.logical_min < axis.logical_max)
            && self
                .y
                .is_some_and(|axis| axis.logical_min < axis.logical_max)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PtpTouchpadLayout {
    pub report_id: Option<u8>,
    pub total_bytes: usize,
    pub buttons: [Option<HidField>; 3],
    pub contact_count: Option<HidField>,
    pub slots: Vec<PtpContactSlot>,
}

#[derive(Clone, Copy, Default)]
struct GlobalItems {
    usage_page: u16,
    logical_min: i64,
    logical_max: i64,
    report_size: usize,
    report_count: usize,
    report_id: Option<u8>,
}

#[derive(Clone, Default)]
struct PtpAccumulator {
    report_id: Option<u8>,
    bit_pos: usize,
    buttons: [Option<HidField>; 3],
    contact_count: Option<HidField>,
    slots: Vec<PtpContactSlot>,
    active_slot: PtpContactSlot,
}

impl PtpAccumulator {
    fn finalize_finger(&mut self) {
        let finger = core::mem::take(&mut self.active_slot);
        if finger.is_valid() && self.slots.len() < MAX_CONTACT_SLOTS {
            self.slots.push(finger);
        }
    }

    fn into_layout(self) -> Option<PtpTouchpadLayout> {
        if self.slots.is_empty() {
            return None;
        }
        let header_bits = if self.report_id.is_some() {
            8usize
        } else {
            0usize
        };
        let total_bits = header_bits + self.bit_pos;
        Some(PtpTouchpadLayout {
            report_id: self.report_id,
            total_bytes: (total_bits + 7) / 8,
            buttons: self.buttons,
            contact_count: self.contact_count,
            slots: self.slots,
        })
    }
}

pub fn parse_ptp_touchpad_report(desc: &[u8]) -> Option<PtpTouchpadLayout> {
    let mut global = GlobalItems::default();
    let mut stack = [GlobalItems::default(); 6];
    let mut sp = 0usize;

    let mut usages = Vec::new();
    let mut usage_min = None;

    let mut col_stack = [(0u32, 0u32); 12];
    let mut col_sp = 0usize;
    let mut acc_list: Vec<PtpAccumulator> = Vec::new();

    let mut i = 0usize;
    while i < desc.len() {
        let prefix = desc[i];
        if prefix == 0xFE {
            let next = i + 3 + usize::from(*desc.get(i + 1)?);
            desc.get(i..next)?;
            i = next;
            continue;
        }
        let size = match prefix & 0x03 {
            0 => 0usize,
            1 => 1,
            2 => 2,
            _ => 4,
        };
        let data = desc.get(i + 1..i + 1 + size)?;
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
        let tag = (prefix >> 4) & 0x0F;
        let typ = (prefix >> 2) & 0x03;
        let local_usage = || {
            if size < 4 {
                (u32::from(global.usage_page) << 16) | uval
            } else {
                uval
            }
        };

        match (typ, tag) {
            // Global items
            (1, 0) => global.usage_page = u16::try_from(uval).ok()?,
            (1, 1) => global.logical_min = i64::from(sval),
            (1, 2) => {
                global.logical_max = if global.logical_min < 0 {
                    i64::from(sval)
                } else {
                    i64::from(uval)
                };
            }
            (1, 7) => global.report_size = usize::try_from(uval).ok()?,
            (1, 8) => global.report_id = Some(u8::try_from(uval).ok().filter(|&id| id != 0)?),
            (1, 9) => global.report_count = usize::try_from(uval).ok()?,
            (1, 10) => {
                *stack.get_mut(sp)? = global;
                sp += 1;
            }
            (1, 11) => {
                sp = sp.checked_sub(1)?;
                global = stack[sp];
            }
            // Local items
            (2, 0) => {
                let usage = local_usage();
                usages.push((usage, usage));
            }
            (2, 1) => usage_min = Some(local_usage()),
            (2, 2) => {
                let start = usage_min.take()?;
                let end = local_usage();
                if start > end || start >> 16 != end >> 16 {
                    return None;
                }
                usages.push((start, end));
            }
            // Main items consume the local usages even when the item is ignored.
            (0, 10) => {
                *col_stack.get_mut(col_sp)? = (resolve_usage(&usages, 0), uval);
                col_sp += 1;
            }
            (0, 12) => {
                col_sp = col_sp.checked_sub(1)?;
                if col_stack[0] == TOUCHPAD_APPLICATION && col_stack[col_sp] == FINGER_COLLECTION {
                    for acc in &mut acc_list {
                        acc.finalize_finger();
                    }
                }
            }
            (0, 8) => {
                let collections = &col_stack[..col_sp];
                let in_touchpad = collections.first() == Some(&TOUCHPAD_APPLICATION);
                let header_bits = if global.report_id.is_some() { 8 } else { 0 };
                let total_bits = global.report_size.checked_mul(global.report_count)?;
                let idx = find_or_create_acc(&mut acc_list, global.report_id);
                let acc = &mut acc_list[idx];
                let base_bit = acc.bit_pos + header_bits;
                acc.bit_pos = acc.bit_pos.checked_add(total_bits)?;
                if acc.bit_pos.checked_add(header_bits)? > MAX_PAYLOAD_BITS {
                    return None;
                }

                // Input offsets are shared by all collections with this report ID.
                if in_touchpad && (uval & 0x07) == 0x02 && (1..=32).contains(&global.report_size) {
                    let in_finger = collections.contains(&FINGER_COLLECTION);
                    for k in 0..global.report_count {
                        let usage = resolve_usage(&usages, k);
                        let target = match usage {
                            0x000D_0042 if in_finger => &mut acc.active_slot.tip_switch,
                            0x000D_0047 if in_finger => &mut acc.active_slot.confidence,
                            0x000D_0051 if in_finger => &mut acc.active_slot.contact_id,
                            0x0001_0030 if in_finger => &mut acc.active_slot.x,
                            0x0001_0031 if in_finger => &mut acc.active_slot.y,
                            0x000D_0054 if !in_finger => &mut acc.contact_count,
                            0x0009_0001..=0x0009_0003 => {
                                &mut acc.buttons[(usage - 0x0009_0001) as usize]
                            }
                            _ => continue,
                        };
                        target.get_or_insert(HidField {
                            bit_offset: (base_bit + k * global.report_size) as u16,
                            size_bits: global.report_size as u8,
                            logical_min: global.logical_min,
                            logical_max: global.logical_max,
                        });
                    }
                }
            }
            _ => {}
        }

        if typ == 0 {
            usages.clear();
            usage_min = None;
        }
        i += 1 + size;
    }

    if col_sp != 0 || sp != 0 {
        return None;
    }
    acc_list
        .into_iter()
        .filter_map(PtpAccumulator::into_layout)
        .max_by_key(|layout| layout.slots.len())
}

fn find_or_create_acc(list: &mut Vec<PtpAccumulator>, report_id: Option<u8>) -> usize {
    if let Some(pos) = list.iter().position(|a| a.report_id == report_id) {
        return pos;
    }
    list.push(PtpAccumulator {
        report_id,
        ..PtpAccumulator::default()
    });
    list.len() - 1
}

fn resolve_usage(usages: &[(u32, u32)], mut index: usize) -> u32 {
    for &(first, last) in usages {
        let count = (last - first) as usize + 1;
        if index < count {
            return first + index as u32;
        }
        index -= count;
    }
    usages.last().map_or(0, |&(_, last)| last)
}

fn read_field_unsigned(packet: &[u8], field: HidField) -> u32 {
    if field.size_bits == 0 || field.size_bits > 32 {
        return 0;
    }
    let start = field.bit_offset as usize;
    let end = start + field.size_bits as usize;
    if end > packet.len() * 8 {
        return 0;
    }
    let mut val = 0u32;
    for bit in 0..field.size_bits as usize {
        let pos = start + bit;
        if ((packet[pos / 8] >> (pos % 8)) & 1) != 0 {
            val |= 1u32 << bit;
        }
    }
    val
}

fn scaled_coordinate(packet: &[u8], field: HidField, pixels: i32) -> i32 {
    let raw = read_field_unsigned(packet, field);
    let value = if field.logical_min < 0 {
        let shift = 32 - field.size_bits;
        i64::from(((raw << shift) as i32) >> shift)
    } else {
        i64::from(raw)
    };
    let position = value.clamp(field.logical_min, field.logical_max) - field.logical_min;
    let span = (field.logical_max - field.logical_min).max(128);
    ((position * i64::from(pixels * SUBPIXELS)) / span) as i32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PtpPointerEvent {
    pub dx: i32,
    pub dy: i32,
    pub buttons: u8,
    pub wheel: i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContactKey {
    Id(u32),
    Slot(usize),
}

#[derive(Clone, Copy)]
struct FingerState {
    key: ContactKey,
    x: i32,
    y: i32,
}

const SUBPIXELS: i32 = 16;
const SCROLL_STEP: i32 = 18 * SUBPIXELS;
const TAP_MAX_MOVEMENT: i32 = 18 * SUBPIXELS;
const TAP_MAX_TICKS: u64 = 22;

pub struct PtpTracker {
    fingers: [Option<FingerState>; MAX_CONTACT_SLOTS],
    scroll_accum: i32,
    dx_rem: i32,
    dy_rem: i32,
    prev_touch_count: usize,
    max_touch_count: usize,
    touch_start_tick: u64,
    total_move_abs: i32,
    tap_candidate: bool,
    physical_buttons: u8,
    tap_click_mask: u8,
}

impl PtpTracker {
    pub const fn new() -> Self {
        Self {
            fingers: [None; MAX_CONTACT_SLOTS],
            scroll_accum: 0,
            dx_rem: 0,
            dy_rem: 0,
            prev_touch_count: 0,
            max_touch_count: 0,
            touch_start_tick: 0,
            total_move_abs: 0,
            tap_candidate: false,
            physical_buttons: 0,
            tap_click_mask: 0,
        }
    }

    pub fn release_tap_if_pending(&mut self) -> Option<PtpPointerEvent> {
        if self.tap_click_mask != 0 {
            self.tap_click_mask = 0;
            return Some(PtpPointerEvent {
                dx: 0,
                dy: 0,
                buttons: self.physical_buttons,
                wheel: 0,
            });
        }
        None
    }

    pub fn process_packet(
        &mut self,
        layout: &PtpTouchpadLayout,
        packet: &[u8],
        now_ticks: u64,
    ) -> Option<PtpPointerEvent> {
        if let Some(expected_id) = layout.report_id {
            if packet.first().copied() != Some(expected_id) {
                return None;
            }
        }
        if packet.len() < layout.total_bytes {
            return None;
        }

        let slot_count = layout.contact_count.map_or(layout.slots.len(), |field| {
            read_field_unsigned(packet, field) as usize
        });
        if slot_count > layout.slots.len() {
            // This tracker expects a complete parallel contact frame.
            self.tap_candidate = false;
            return None;
        }

        let mut fingers: [Option<FingerState>; MAX_CONTACT_SLOTS] = [None; MAX_CONTACT_SLOTS];
        let mut active_count = 0;
        let mut matched_count = 0;
        let mut summed_dx = 0;
        let mut summed_dy = 0;
        let mut movement = 0;
        let mut low_confidence = false;

        for (slot_idx, slot) in layout.slots.iter().take(slot_count).enumerate() {
            let Some(tip_f) = slot.tip_switch else {
                continue;
            };
            let Some(x_f) = slot.x else { continue };
            let Some(y_f) = slot.y else { continue };
            if read_field_unsigned(packet, tip_f) == 0 {
                continue;
            }
            if slot
                .confidence
                .is_some_and(|f| read_field_unsigned(packet, f) == 0)
            {
                low_confidence = true;
                continue;
            }

            let key = slot.contact_id.map_or(ContactKey::Slot(slot_idx), |field| {
                ContactKey::Id(read_field_unsigned(packet, field))
            });
            if fingers[..active_count]
                .iter()
                .flatten()
                .any(|finger| finger.key == key)
            {
                return None;
            }
            // Scale a full pad traversal to 960 by 600 pixels with subpixel carry.
            let x = scaled_coordinate(packet, x_f, 960);
            let y = scaled_coordinate(packet, y_f, 600);
            if let Some(previous) = self
                .fingers
                .iter()
                .flatten()
                .find(|finger| finger.key == key)
            {
                let dx = x - previous.x;
                let dy = y - previous.y;
                summed_dx += dx;
                summed_dy += dy;
                matched_count += 1;
                movement = movement.max(dx.abs() + dy.abs());
            }
            fingers[active_count] = Some(FingerState { key, x, y });
            active_count += 1;
        }
        self.fingers = fingers;

        let mut raw_buttons = 0;
        for (index, button) in layout.buttons.iter().enumerate() {
            if button.is_some_and(|field| read_field_unsigned(packet, field) != 0) {
                raw_buttons |= 1 << index;
            }
        }
        let clickpad = layout.buttons[1].is_none() && layout.buttons[2].is_none();
        let buttons = match (raw_buttons, clickpad, self.physical_buttons) {
            (1, true, held) if held != 0 => held,
            (1, true, _) if active_count >= 2 => 2,
            _ => raw_buttons,
        };

        let mut dx = 0;
        let mut dy = 0;
        let mut wheel = 0;
        if active_count == 1 && self.prev_touch_count <= 1 {
            let tot_x = self.dx_rem + summed_dx;
            let tot_y = self.dy_rem + summed_dy;
            dx = tot_x / SUBPIXELS;
            dy = tot_y / SUBPIXELS;
            self.dx_rem = tot_x % SUBPIXELS;
            self.dy_rem = tot_y % SUBPIXELS;
            self.scroll_accum = 0;
        } else if active_count >= 2 && matched_count > 0 {
            self.scroll_accum += summed_dy / matched_count;
            wheel = -(self.scroll_accum / SCROLL_STEP);
            self.scroll_accum %= SCROLL_STEP;
            self.dx_rem = 0;
            self.dy_rem = 0;
        } else {
            self.dx_rem = 0;
            self.dy_rem = 0;
            self.scroll_accum = 0;
        }

        // A tap requires a short gesture with no physical click or palm contact.
        if self.prev_touch_count == 0 && active_count > 0 {
            self.touch_start_tick = now_ticks;
            self.max_touch_count = 0;
            self.total_move_abs = 0;
            self.tap_candidate = true;
        }
        if low_confidence
            || raw_buttons != 0
            || self.physical_buttons != 0
            || (self.prev_touch_count > 0 && active_count > 0 && matched_count == 0)
        {
            self.tap_candidate = false;
        }
        self.physical_buttons = buttons;
        self.max_touch_count = self.max_touch_count.max(active_count);
        self.total_move_abs = self.total_move_abs.saturating_add(movement);

        if self.prev_touch_count > 0 && active_count == 0 {
            let held_ticks = now_ticks.saturating_sub(self.touch_start_tick);
            if self.tap_candidate
                && held_ticks <= TAP_MAX_TICKS
                && self.total_move_abs <= TAP_MAX_MOVEMENT
            {
                self.tap_click_mask = match self.max_touch_count {
                    1 => 1,
                    2 => 2,
                    _ => 0,
                };
            }
            self.max_touch_count = 0;
            self.total_move_abs = 0;
            self.tap_candidate = false;
        }

        self.prev_touch_count = active_count;

        Some(PtpPointerEvent {
            dx,
            dy,
            buttons: buttons | self.tap_click_mask,
            wheel,
        })
    }
}
