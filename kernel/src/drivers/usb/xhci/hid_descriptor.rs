//! Select HID interrupt-IN endpoints from the default USB configuration interfaces.

use super::super::hid_keyboard::BOOT_KEYBOARD_REPORT_LEN;

const MAX_REPORT_DESCRIPTOR_LEN: u16 = 2048;

#[derive(Clone, Copy)]
pub(super) enum HidInterface {
    BootKeyboard,
    BootMouse,
    ReportPointer,
}

#[derive(Clone, Copy)]
pub(super) struct HidEndpointInfo {
    pub(super) iface_num: u8,
    pub(super) ep_addr: u8,
    pub(super) ep_mps: u16,
    pub(super) ep_interval: u8,
    pub(super) interface: HidInterface,
    pub(super) report_desc_len: u16,
}

pub(super) struct HidEndpoints {
    pub(super) config_value: u8,
    pub(super) keyboard: Option<HidEndpointInfo>,
    pub(super) pointer: Option<HidEndpointInfo>,
    pub(super) pointer_candidates: [Option<HidEndpointInfo>; 4],
}

impl HidEndpoints {
    fn push_pointer(&mut self, info: HidEndpointInfo) {
        let is_boot = matches!(info.interface, HidInterface::BootMouse);
        let replace_primary = self.pointer.is_none()
            || (is_boot
                && self
                    .pointer
                    .is_some_and(|existing| matches!(existing.interface, HidInterface::ReportPointer)));
        if replace_primary {
            self.pointer = Some(info);
        }
        if is_boot {
            for idx in (1..self.pointer_candidates.len()).rev() {
                self.pointer_candidates[idx] = self.pointer_candidates[idx - 1];
            }
            self.pointer_candidates[0] = Some(info);
        } else {
            for slot in &mut self.pointer_candidates {
                if slot.is_none() {
                    *slot = Some(info);
                    break;
                }
            }
        }
    }
}

struct Interface {
    number: u8,
    default_alt: bool,
    remaining_endpoints: u8,
    kind: Option<HidInterface>,
    report_desc_len: u16,
}

pub(super) fn parse_hid_endpoints(
    desc: &[u8],
    speed: u8,
    allow_keyboard: bool,
    allow_pointer: bool,
) -> Option<HidEndpoints> {
    let header = desc.get(..9)?;
    if header[0] != 9
        || header[1] != 2
        || usize::from(u16::from_le_bytes([header[2], header[3]])) != desc.len()
        || header[5] == 0
    {
        return None;
    }
    let max_packet = match speed {
        0 => return None,
        2 => 8,
        1 => 64,
        _ => 1024,
    };
    let mut remaining = &desc[9..];
    let mut iface: Option<Interface> = None;
    let mut default_interfaces = [false; 256];
    let mut interface_count = 0;
    let mut active_endpoints = 0u32;
    let mut selected = HidEndpoints {
        config_value: header[5],
        keyboard: None,
        pointer: None,
        pointer_candidates: [None; 4],
    };
    while let Some(&length) = remaining.first() {
        let len = usize::from(length);
        if len < 2 {
            return None;
        }
        let (item, rest) = remaining.split_at_checked(len)?;
        remaining = rest;
        match item[1] {
            2 => return None,
            4 => {
                let item = item.get(..9)?;
                if iface.is_some_and(|iface| iface.remaining_endpoints != 0) {
                    return None;
                }
                let default_alt = item[3] == 0;
                if default_alt {
                    let seen = &mut default_interfaces[usize::from(item[2])];
                    if core::mem::replace(seen, true) {
                        return None;
                    }
                    interface_count += 1;
                }
                let kind = match (default_alt, item[4], item[5], item[6], item[7]) {
                    (true, 1.., 3, 1, 1) if allow_keyboard => Some(HidInterface::BootKeyboard),
                    (true, 1.., 3, 1, 1) => None,
                    (true, 1.., 3, 1, 2) if allow_pointer => Some(HidInterface::BootMouse),
                    (true, 1.., 3, _, _) if allow_pointer => Some(HidInterface::ReportPointer),
                    _ => None,
                };
                iface = Some(Interface {
                    number: item[2],
                    default_alt,
                    remaining_endpoints: item[4],
                    kind,
                    report_desc_len: 0,
                });
            }
            0x21 => {
                if let Some(iface) = iface.as_mut().filter(|iface| iface.kind.is_some()) {
                    let count = usize::from(*item.get(5)?);
                    let hid_descs = item.get(6..6 + 3 * count)?;
                    iface.report_desc_len = hid_descs
                        .chunks_exact(3)
                        .find(|sub| sub[0] == 0x22)
                        .map_or(0, |sub| u16::from_le_bytes([sub[1], sub[2]]));
                }
            }
            5 => {
                let item = item.get(..7)?;
                let iface = iface.as_mut()?;
                iface.remaining_endpoints = iface.remaining_endpoints.checked_sub(1)?;
                if !iface.default_alt {
                    continue;
                }
                let ep_addr = item[2];
                let ep_num = ep_addr & 0x0f;
                if ep_addr & 0x70 != 0 || ep_num == 0 {
                    return None;
                }
                // Opposite directions have distinct DCIs. Match all active
                // endpoint addresses even on interfaces handled elsewhere.
                let dci = 2 * ep_num + (ep_addr >> 7);
                let bit = 1 << dci;
                if active_endpoints & bit != 0 {
                    return None;
                }
                active_endpoints |= bit;

                let Some(interface) = iface.kind else {
                    continue;
                };
                let report_desc_len = iface.report_desc_len;
                let mps = u16::from_le_bytes([item[4], item[5]]) & 0x07FF;
                let interval = item[6];
                let minimum = match interface {
                    HidInterface::BootKeyboard => BOOT_KEYBOARD_REPORT_LEN as u16,
                    HidInterface::BootMouse => 3,
                    HidInterface::ReportPointer
                        if (6..=MAX_REPORT_DESCRIPTOR_LEN).contains(&report_desc_len) =>
                    {
                        3
                    }
                    HidInterface::ReportPointer => continue,
                };
                if ep_addr & 0x80 == 0
                    || item[3] & 3 != 3
                    || !(minimum..=max_packet).contains(&mps)
                    || interval == 0
                {
                    continue;
                }
                let info = HidEndpointInfo {
                    iface_num: iface.number,
                    ep_addr,
                    ep_mps: mps,
                    ep_interval: interval,
                    interface,
                    report_desc_len,
                };
                match interface {
                    HidInterface::BootKeyboard => {
                        if selected.keyboard.is_none() {
                            selected.keyboard = Some(info);
                        }
                    }
                    HidInterface::BootMouse | HidInterface::ReportPointer => {
                        selected.push_pointer(info);
                    }
                }
            }
            _ => {}
        }
    }
    if iface.is_some_and(|iface| iface.remaining_endpoints != 0)
        || interface_count != usize::from(header[4])
    {
        return None;
    }
    (selected.keyboard.is_some() || selected.pointer.is_some()).then_some(selected)
}
