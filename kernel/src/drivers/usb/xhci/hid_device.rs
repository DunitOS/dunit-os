//! Address one directly attached HID device and configure its selected interfaces.

use super::super::hid_keyboard::{BootKeyboard, BOOT_KEYBOARD_REPORT_LEN};
use super::super::hid_mouse;
use super::hid_descriptor::{parse_hid_endpoints, HidEndpointInfo, HidEndpoints, HidInterface};
use super::{
    compute_xhci_interval, diag_dec, diag_hex, diag_str, read16, read32, read8, recover_halted_ep0,
    ring_doorbell, send_command, trb_type, write32, write64, write_dec, zero_page, Arena, DmaPage,
    HidEndpoint, HidKind, RingProducer, XhciController, XhciError, XhciRings, MAX_HID_REPORT_BYTES,
    PAGE_SIZE, TRB_DIR_IN, TRB_IDT, TRB_IOC, TRB_ISP, TRB_TYPE_ADDRESS_DEVICE_COMMAND,
    TRB_TYPE_CONFIGURE_ENDPOINT_COMMAND, TRB_TYPE_DATA_STAGE, TRB_TYPE_ENABLE_SLOT_COMMAND,
    TRB_TYPE_EVALUATE_CONTEXT_COMMAND, TRB_TYPE_SETUP_STAGE, TRB_TYPE_STATUS_STAGE,
};
use crate::serial_write;
use core::sync::atomic::{fence, Ordering};

struct HidDevice<'a> {
    rings: &'a mut XhciRings,
    dma: &'a mut Arena,
    doorbells: usize,
    port_num: u8,
    speed: u8,
    slot_id: u8,
    context_size: usize,
    output_context: DmaPage,
    input_context: DmaPage,
    ep0: RingProducer,
    data: DmaPage,
}

impl<'a> HidDevice<'a> {
    fn open(
        controller: XhciController,
        doorbells: usize,
        rings: &'a mut XhciRings,
        dma: &'a mut Arena,
        port_num: u8,
        speed: u8,
    ) -> Result<Option<Self>, XhciError> {
        let slot_id = send_command(
            doorbells,
            rings,
            0,
            0,
            trb_type(TRB_TYPE_ENABLE_SLOT_COMMAND),
        )?;
        if slot_id == 0 || slot_id > controller.max_slots {
            return Err(XhciError::CommandFailed);
        }
        serial_write("[USB:xHCI] Enable Slot completed slot=");
        write_dec(slot_id as usize);
        serial_write("\r\n");

        let output_context = dma.allocate()?;
        let input_context = dma.allocate()?;
        let ep0 = RingProducer::new(dma.allocate()?);
        let data = dma.allocate()?;
        let mut device = Self {
            rings,
            dma,
            doorbells,
            port_num,
            speed,
            slot_id,
            context_size: controller.context_size,
            output_context,
            input_context,
            ep0,
            data,
        };
        write64(
            device.rings.dcbaa.virt,
            usize::from(slot_id) * 8,
            device.output_context.phys,
        );

        let init_mps = match speed {
            1 | 2 => 8,
            3 => 64,
            _ => 512,
        };
        let ctx = device.input_context.virt;
        let slot = ctx + device.context_size;
        write32(ctx, 4, (1 << 0) | (1 << 1));
        write32(slot, 0, (u32::from(speed) << 20) | (1 << 27));
        write32(slot, 4, u32::from(port_num) << 16);
        device.write_ep0_context(init_mps);
        device.command_with_context(TRB_TYPE_ADDRESS_DEVICE_COMMAND)?;

        // bMaxPacketSize0 is at byte seven of the device descriptor.
        let received = device.control([0x80, 0x06, 0, 1, 0, 0, 8, 0], 8)?;
        if received != Some(8) || read8(device.data.virt, 0) < 18 || read8(device.data.virt, 1) != 1
        {
            return Ok(None);
        }
        let packet_size = read8(device.data.virt, 7);
        let dev_mps0 = match (speed, packet_size) {
            (1, 8 | 16 | 32 | 64) | (2, 8) | (3, 64) => u32::from(packet_size),
            (4.., 9) => 512,
            _ => return Ok(None),
        };
        if dev_mps0 != init_mps {
            zero_page(device.input_context);
            write32(ctx, 4, 1 << 1);
            device.write_ep0_context(dev_mps0);
            device.command_with_context(TRB_TYPE_EVALUATE_CONTEXT_COMMAND)?;
        }
        if device.control([0x80, 0x06, 0, 1, 0, 0, 18, 0], 18)? == Some(18) {
            let cls = read8(device.data.virt, 4);
            let sub = read8(device.data.virt, 5);
            let pro = read8(device.data.virt, 6);
            let vid = read16(device.data.virt, 8);
            let pid = read16(device.data.virt, 10);
            diag_str("  dev p=");
            diag_dec(port_num as usize);
            diag_str(" ");
            diag_hex(vid as u64, 4);
            diag_str(":");
            diag_hex(pid as u64, 4);
            diag_str(" cls=");
            diag_hex(cls as u64, 2);
            diag_str("/");
            diag_hex(sub as u64, 2);
            diag_str("/");
            diag_hex(pro as u64, 2);
            diag_str(" mps0=");
            diag_dec(dev_mps0 as usize);
            diag_str("\n");
        }
        Ok(Some(device))
    }

    fn write_ep0_context(&self, max_packet: u32) {
        let ep0 = self.input_context.virt + 2 * self.context_size;
        write32(ep0, 4, (3 << 1) | (4 << 3) | (max_packet << 16));
        write64(ep0, 8, self.ep0.page.phys | 1);
        write32(ep0, 16, 8);
    }

    fn command_with_context(&mut self, command: u32) -> Result<(), XhciError> {
        send_command(
            self.doorbells,
            self.rings,
            self.input_context.phys,
            0,
            trb_type(command) | (u32::from(self.slot_id) << 24),
        )?;
        Ok(())
    }

    fn control(&mut self, setup: [u8; 8], requested: u16) -> Result<Option<usize>, XhciError> {
        let trt = if requested > 0 { 3u32 << 16 } else { 0 };
        self.ep0.enqueue(
            u64::from_le_bytes(setup),
            8,
            trb_type(TRB_TYPE_SETUP_STAGE) | TRB_IDT | trt,
        );
        let data_trb = if requested > 0 {
            zero_page(self.data);
            Some(self.ep0.enqueue(
                self.data.phys,
                u32::from(requested),
                trb_type(TRB_TYPE_DATA_STAGE) | TRB_DIR_IN | TRB_ISP,
            ))
        } else {
            None
        };
        let status_dir = if requested > 0 { 0 } else { TRB_DIR_IN };
        let status_trb =
            self.ep0
                .enqueue(0, 0, trb_type(TRB_TYPE_STATUS_STAGE) | TRB_IOC | status_dir);
        fence(Ordering::Release);
        ring_doorbell(self.doorbells, self.slot_id as usize, 1);
        let result = self.rings.events.wait_control(
            self.slot_id,
            data_trb,
            status_trb,
            usize::from(requested),
        )?;
        if result.is_none() {
            recover_halted_ep0(self.doorbells, self.rings, self.slot_id, &self.ep0)?;
        }
        Ok(result)
    }

    fn read_configuration(
        &mut self,
        allow_keyboard: bool,
        allow_pointer: bool,
    ) -> Result<Option<HidEndpoints>, XhciError> {
        // Read the header first, then fetch the complete configuration within one DMA page.
        let received = self.control([0x80, 0x06, 0, 2, 0, 0, 9, 0], 9)?;
        if received != Some(9) || read8(self.data.virt, 0) != 9 || read8(self.data.virt, 1) != 2 {
            return Ok(None);
        }
        let length = read16(self.data.virt, 2);
        if !(9..=PAGE_SIZE).contains(&usize::from(length)) {
            return Ok(None);
        }
        let [lo, hi] = length.to_le_bytes();
        let received = self.control([0x80, 0x06, 0, 2, 0, 0, lo, hi], length)?;
        if received != Some(usize::from(length)) {
            return Ok(None);
        }
        // EP0 completed the IN and status stages. The parser retains no DMA references.
        let desc =
            unsafe { core::slice::from_raw_parts(self.data.virt as *const u8, length.into()) };
        diag_interfaces(self.port_num, desc);
        Ok(parse_hid_endpoints(
            desc,
            self.speed,
            allow_keyboard,
            allow_pointer,
        ))
    }

    fn interface_kind(&mut self, candidate: HidEndpointInfo) -> Result<Option<HidKind>, XhciError> {
        let iface = candidate.iface_num;
        match candidate.interface {
            HidInterface::BootKeyboard => {
                let received = self.control([0x21, 0x0B, 0, 0, iface, 0, 0, 0], 0)?;
                Ok((received == Some(0)).then(|| HidKind::Keyboard(BootKeyboard::new())))
            }
            HidInterface::BootMouse => {
                let _ = self.control([0x21, 0x0B, 0, 0, iface, 0, 0, 0], 0)?;
                diag_str("  if=");
                diag_dec(iface as usize);
                diag_str(" boot_mouse\n");
                Ok(Some(HidKind::BootMouse))
            }
            HidInterface::ReportPointer => {
                let length = candidate.report_desc_len;
                let [lo, hi] = length.to_le_bytes();
                let received = self.control([0x81, 0x06, 0, 0x22, iface, 0, lo, hi], length)?;
                if received != Some(usize::from(length)) {
                    diag_str("  if=");
                    diag_dec(iface as usize);
                    diag_str(" rdesc read ERR\n");
                    return Ok(None);
                }
                let desc = unsafe {
                    core::slice::from_raw_parts(self.data.virt as *const u8, length.into())
                };
                let parsed = hid_mouse::parse_hid_pointer_report(desc);
                diag_str("  if=");
                diag_dec(iface as usize);
                if let Some(layout) = parsed {
                    diag_str(" report ");
                    diag_layout(&layout);
                } else {
                    diag_str(" report parse_none len=");
                    diag_dec(length as usize);
                    diag_str("\n");
                }
                Ok(parsed.map(HidKind::Report))
            }
        }
    }

    fn add_endpoint(
        &mut self,
        candidate: HidEndpointInfo,
        kind: HidKind,
    ) -> Result<HidEndpoint, XhciError> {
        let dci = (candidate.ep_addr & 0x0F) * 2 + 1;
        let mps = u32::from(candidate.ep_mps);
        let report_bytes = if matches!(kind, HidKind::Keyboard(_)) {
            BOOT_KEYBOARD_REPORT_LEN
        } else {
            (mps as usize).min(MAX_HID_REPORT_BYTES)
        };
        let ring = RingProducer::new(self.dma.allocate()?);
        let buf = self.dma.allocate()?;
        let interval = compute_xhci_interval(self.speed, candidate.ep_interval);
        let ep = self.input_context.virt + (1 + usize::from(dci)) * self.context_size;
        write32(ep, 0, u32::from(interval) << 16);
        write32(ep, 4, (3 << 1) | (7 << 3) | (mps << 16));
        write64(ep, 8, ring.page.phys | 1);
        write32(ep, 16, report_bytes as u32 | (mps << 16));
        Ok(HidEndpoint {
            port_num: self.port_num,
            slot_id: self.slot_id,
            dci,
            report_bytes,
            ring,
            buf,
            kind,
        })
    }
}

pub(super) fn configure_hid_on_port(
    controller: XhciController,
    doorbells: usize,
    rings: &mut XhciRings,
    dma: &mut Arena,
    port_num: u8,
    speed: u8,
    allow_keyboard: bool,
    allow_pointer: bool,
) -> Result<[Option<HidEndpoint>; 2], XhciError> {
    let mut endpoints = [None, None];
    let Some(mut device) = HidDevice::open(controller, doorbells, rings, dma, port_num, speed)?
    else {
        return Ok(endpoints);
    };
    let Some(selected) = device.read_configuration(allow_keyboard, allow_pointer)? else {
        diag_str("  cfg_parse=none\n");
        return Ok(endpoints);
    };
    if device.control([0, 0x09, selected.config_value, 0, 0, 0, 0, 0], 0)? != Some(0) {
        diag_str("  set_cfg ERR\n");
        return Ok(endpoints);
    }

    let pointer_candidates = selected.pointer_candidates;
    let ctx = device.input_context.virt;
    let slot = ctx + device.context_size;
    zero_page(device.input_context);
    unsafe {
        core::ptr::copy_nonoverlapping(
            device.output_context.virt as *const u8,
            slot as *mut u8,
            device.context_size,
        );
    }

    for candidate in pointer_candidates.into_iter().flatten() {
        if let Some(kind) = device.interface_kind(candidate)? {
            let _ = device.control([0x21, 0x0A, 0, 0, candidate.iface_num, 0, 0, 0], 0)?;
            endpoints[1] = Some(device.add_endpoint(candidate, kind)?);
            break;
        }
    }
    if let Some(candidate) = selected.keyboard {
        if let Some(kind) = device.interface_kind(candidate)? {
            let _ = device.control([0x21, 0x0A, 0, 0, candidate.iface_num, 0, 0, 0], 0)?;
            endpoints[0] = Some(device.add_endpoint(candidate, kind)?);
        }
    }
    let dcis = endpoints.iter().flatten().map(|endpoint| endpoint.dci);
    if write_configure_context_header(ctx, slot, dcis) {
        device.command_with_context(TRB_TYPE_CONFIGURE_ENDPOINT_COMMAND)?;
    }
    Ok(endpoints)
}

fn write_configure_context_header(ctx: usize, slot: usize, dcis: impl Iterator<Item = u8>) -> bool {
    let slot_word = read32(slot, 0);
    let (add, last_dci) = dcis.fold((1u32, slot_word >> 27), |(add, last_dci), dci| {
        (add | (1 << dci), last_dci.max(u32::from(dci)))
    });
    if add == 1 {
        return false;
    }
    write32(ctx, 4, add);
    write32(slot, 0, (slot_word & !(0x1F << 27)) | (last_dci << 27));
    true
}

fn diag_layout(layout: &hid_mouse::HidPointerLayout) {
    if let Some(id) = layout.report_id {
        diag_str("id=");
        diag_dec(id as usize);
        diag_str(" ");
    }
    diag_str("btn=");
    diag_dec(layout.buttons_count as usize);
    diag_str("@");
    diag_dec(layout.buttons_offset_bits as usize);
    diag_str(" x=");
    diag_dec(layout.x.size_bits as usize);
    diag_str("b@");
    diag_dec(layout.x.offset_bits as usize);
    diag_str(" y=");
    diag_dec(layout.y.size_bits as usize);
    diag_str("b@");
    diag_dec(layout.y.offset_bits as usize);
    if let Some(w) = layout.wheel {
        diag_str(" w=");
        diag_dec(w.size_bits as usize);
        diag_str("b@");
        diag_dec(w.offset_bits as usize);
    }
    diag_str("\n");
}

fn diag_interfaces(port_num: u8, desc: &[u8]) {
    if desc.len() < 9 {
        return;
    }
    let mut rem = &desc[9..];
    while let Some(&len) = rem.first() {
        let len = usize::from(len);
        if len < 2 || len > rem.len() {
            break;
        }
        let (item, rest) = rem.split_at(len);
        rem = rest;
        if item[1] == 4 && item.len() >= 9 {
            diag_str("  p=");
            diag_dec(port_num as usize);
            diag_str(" if=");
            diag_dec(item[2] as usize);
            diag_str(" alt=");
            diag_dec(item[3] as usize);
            diag_str(" cls=");
            diag_hex(item[5] as u64, 2);
            diag_str("/");
            diag_hex(item[6] as u64, 2);
            diag_str("/");
            diag_hex(item[7] as u64, 2);
            diag_str(" eps=");
            diag_dec(item[4] as usize);
            diag_str("\n");
        } else if item[1] == 0x21 && item.len() >= 9 {
            let count = usize::from(item[5]);
            if 6 + 3 * count <= item.len() {
                let rlen = item[6..6 + 3 * count]
                    .chunks_exact(3)
                    .find(|sub| sub[0] == 0x22)
                    .map_or(0, |sub| u16::from_le_bytes([sub[1], sub[2]]));
                diag_str("    hid rdesc=");
                diag_dec(rlen as usize);
                diag_str("\n");
            }
        } else if item[1] == 5 && item.len() >= 7 {
            let mps = u16::from_le_bytes([item[4], item[5]]) & 0x07FF;
            diag_str("    ep=");
            diag_hex(item[2] as u64, 2);
            diag_str(" attr=");
            diag_hex(item[3] as u64, 2);
            diag_str(" mps=");
            diag_dec(mps as usize);
            diag_str(" iv=");
            diag_dec(item[6] as usize);
            diag_str("\n");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::write_configure_context_header;

    #[test]
    fn configure_adds_both_endpoints_and_keeps_the_highest_context_entry() {
        for dcis in [[3, 31], [31, 3]] {
            let mut input_control = [0u32; 2];
            let mut slot_context = [0u32; 8];
            slot_context[0] = (1 << 27) | (3 << 20);
            assert!(write_configure_context_header(
                input_control.as_mut_ptr() as usize,
                slot_context.as_mut_ptr() as usize,
                dcis.into_iter()
            ));
            assert_eq!(input_control, [0, 1 | (1 << 3) | (1 << 31)]);
            assert_eq!(slot_context[0], (31 << 27) | (3 << 20));
        }
    }
}
