//! Address one directly attached HID device and configure its selected interfaces.

use super::super::hid_keyboard::{BootKeyboard, BOOT_KEYBOARD_REPORT_LEN};
use super::super::hid_mouse;
use super::hid_descriptor::{parse_hid_endpoints, HidEndpointInfo, HidEndpoints, HidInterface};
use super::{
    alloc_dma_page, compute_xhci_interval, read16, read32, read8, ring_doorbell, send_command,
    trb_type, write32, write64, write_dec, zero_page, DmaPage, HidEndpoint, HidKind, RingProducer,
    XhciController, XhciError, XhciRings, MAX_HID_REPORT_BYTES, PAGE_SIZE, TRB_DIR_IN, TRB_IDT,
    TRB_IOC, TRB_ISP, TRB_TYPE_ADDRESS_DEVICE_COMMAND, TRB_TYPE_CONFIGURE_ENDPOINT_COMMAND,
    TRB_TYPE_DATA_STAGE, TRB_TYPE_ENABLE_SLOT_COMMAND, TRB_TYPE_EVALUATE_CONTEXT_COMMAND,
    TRB_TYPE_SETUP_STAGE, TRB_TYPE_STATUS_STAGE,
};
use crate::serial_write;
use core::sync::atomic::{fence, Ordering};

struct HidDevice<'a> {
    rings: &'a mut XhciRings,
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

        let mut device = Self {
            rings,
            doorbells,
            port_num,
            speed,
            slot_id,
            context_size: controller.context_size,
            output_context: alloc_dma_page()?,
            input_context: alloc_dma_page()?,
            ep0: RingProducer::new(alloc_dma_page()?),
            data: alloc_dma_page()?,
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
        self.rings
            .events
            .wait_control(self.slot_id, data_trb, status_trb, usize::from(requested))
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
            HidInterface::BootKeyboard | HidInterface::BootMouse => {
                let received = self.control([0x21, 0x0B, 0, 0, iface, 0, 0, 0], 0)?;
                if matches!(candidate.interface, HidInterface::BootMouse) {
                    return Ok(Some(HidKind::BootMouse));
                }
                Ok((received == Some(0)).then(|| HidKind::Keyboard(BootKeyboard::new())))
            }
            HidInterface::ReportPointer => {
                let length = candidate.report_desc_len;
                let [lo, hi] = length.to_le_bytes();
                let received = self.control([0x81, 0x06, 0, 0x22, iface, 0, lo, hi], length)?;
                if received != Some(usize::from(length)) {
                    return Ok(None);
                }
                let desc = unsafe {
                    core::slice::from_raw_parts(self.data.virt as *const u8, length.into())
                };
                Ok(hid_mouse::parse_hid_pointer_report(desc).map(HidKind::Report))
            }
        }
    }

    fn add_endpoint(
        &self,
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
        let ring = RingProducer::new(alloc_dma_page()?);
        let buf = alloc_dma_page()?;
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
    port_num: u8,
    speed: u8,
    allow_keyboard: bool,
    allow_pointer: bool,
) -> Result<[Option<HidEndpoint>; 2], XhciError> {
    let mut endpoints = [None, None];
    let Some(mut device) = HidDevice::open(controller, doorbells, rings, port_num, speed)? else {
        return Ok(endpoints);
    };
    let Some(selected) = device.read_configuration(allow_keyboard, allow_pointer)? else {
        return Ok(endpoints);
    };
    if device.control([0, 0x09, selected.config_value, 0, 0, 0, 0, 0], 0)? != Some(0) {
        return Ok(endpoints);
    }

    let composite = selected.keyboard.is_some() && selected.pointer.is_some();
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

    for (endpoint, candidate) in endpoints
        .iter_mut()
        .zip([selected.keyboard, selected.pointer])
    {
        let Some(candidate) = candidate else {
            continue;
        };
        let Some(kind) = device.interface_kind(candidate)? else {
            // A failed class request can leave EP0 halted. Keep any endpoint already prepared.
            break;
        };
        if !composite {
            // The optional request remains last on a single-interface device.
            let _ = device.control([0x21, 0x0A, 0, 0, candidate.iface_num, 0, 0, 0], 0)?;
        }
        *endpoint = Some(device.add_endpoint(candidate, kind)?);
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
