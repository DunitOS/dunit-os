use super::hid_descriptor::{parse_hid_endpoints, HidInterface};
use super::transfer_length;

fn hid_config(protocol: u8, subclass: u8, packet_size: u8) -> [u8; 34] {
    [
        9,
        2,
        34,
        0,
        1,
        5,
        0,
        0x80,
        50,
        9,
        4,
        7,
        0,
        1,
        3,
        subclass,
        protocol,
        0,
        9,
        0x21,
        0x11,
        1,
        0,
        1,
        0x22,
        42,
        0,
        7,
        5,
        0x82,
        3,
        packet_size,
        0,
        10,
    ]
}

#[test]
fn binds_boot_keyboard_and_keeps_pointer_kinds() {
    let keyboard = hid_config(1, 1, 8);
    let selected = parse_hid_endpoints(&keyboard, 2, true, false).unwrap();
    let endpoint = selected.keyboard.unwrap();
    assert!(matches!(endpoint.interface, HidInterface::BootKeyboard));
    assert_eq!(selected.config_value, 5);
    assert_eq!(endpoint.iface_num, 7);
    assert_eq!(endpoint.ep_addr, 0x82);
    assert!(selected.pointer.is_none());
    assert!(parse_hid_endpoints(&keyboard, 2, false, true).is_none());

    let mouse = parse_hid_endpoints(&hid_config(2, 1, 4), 1, true, true)
        .unwrap()
        .pointer
        .unwrap();
    assert!(matches!(mouse.interface, HidInterface::BootMouse));
    let tablet = parse_hid_endpoints(&hid_config(0, 0, 8), 1, true, true)
        .unwrap()
        .pointer
        .unwrap();
    assert!(matches!(tablet.interface, HidInterface::ReportPointer));
    assert_eq!(tablet.report_desc_len, 42);
}

fn composite_config(pointer_protocol: u8, pointer_first: bool) -> [u8; 59] {
    let keyboard = hid_config(1, 1, 8);
    let mut pointer = hid_config(pointer_protocol, u8::from(pointer_protocol != 0), 4);
    pointer[11] = 8; // bInterfaceNumber
    pointer[29] = 0x83; // bEndpointAddress
    let mut config = [0; 59];
    config[..9].copy_from_slice(&keyboard[..9]);
    config[2] = config.len() as u8;
    config[4] = 2;
    let (first, second) = if pointer_first {
        (&pointer[9..], &keyboard[9..])
    } else {
        (&keyboard[9..], &pointer[9..])
    };
    config[9..34].copy_from_slice(first);
    config[34..].copy_from_slice(second);
    config
}

#[test]
fn binds_both_composite_interfaces_in_either_order() {
    for pointer_first in [false, true] {
        for pointer_protocol in [0, 2] {
            let config = composite_config(pointer_protocol, pointer_first);
            let selected = parse_hid_endpoints(&config, 1, true, true).unwrap();
            let keyboard = selected.keyboard.unwrap();
            let pointer = selected.pointer.unwrap();
            assert_eq!(selected.config_value, 5);
            assert_eq!((keyboard.iface_num, keyboard.ep_addr), (7, 0x82));
            assert_eq!((pointer.iface_num, pointer.ep_addr), (8, 0x83));
            assert_eq!((keyboard.ep_mps, pointer.ep_mps), (8, 4));
            assert_eq!((keyboard.ep_interval, pointer.ep_interval), (10, 10));
            if pointer_protocol == 0 {
                assert!(matches!(pointer.interface, HidInterface::ReportPointer));
            } else {
                assert!(matches!(pointer.interface, HidInterface::BootMouse));
            }
        }
    }
}

#[test]
fn prefers_a_valid_boot_mouse_over_generic_hid_in_either_order() {
    let defaults = composite_config(2, false);
    let mouse = &defaults[34..];
    let mut generic = hid_config(0, 0, 4);
    generic[11] = 9; // bInterfaceNumber
    generic[29] = 0x84; // bEndpointAddress
    for generic_first in [false, true] {
        let mut config = [0; 84];
        config[..34].copy_from_slice(&defaults[..34]);
        config[2] = config.len() as u8;
        config[4] = 3;
        let (first, second) = if generic_first {
            (&generic[9..], mouse)
        } else {
            (mouse, &generic[9..])
        };
        config[34..59].copy_from_slice(first);
        config[59..].copy_from_slice(second);

        let selected = parse_hid_endpoints(&config, 1, true, true).unwrap();
        assert_eq!(selected.keyboard.unwrap().ep_addr, 0x82);
        let pointer = selected.pointer.unwrap();
        assert!(matches!(pointer.interface, HidInterface::BootMouse));
        assert_eq!((pointer.iface_num, pointer.ep_addr), (8, 0x83));

        let mouse_packet_size = if generic_first { 81 } else { 56 };
        config[mouse_packet_size] = 2;
        let fallback = parse_hid_endpoints(&config, 1, true, true)
            .unwrap()
            .pointer
            .unwrap();
        assert!(matches!(fallback.interface, HidInterface::ReportPointer));
        assert_eq!((fallback.iface_num, fallback.ep_addr), (9, 0x84));
    }
}

#[test]
fn independent_permissions_and_endpoint_limits_preserve_a_usable_sibling() {
    let mut config = composite_config(2, false);
    let keyboard_only = parse_hid_endpoints(&config, 1, true, false).unwrap();
    let pointer_only = parse_hid_endpoints(&config, 1, false, true).unwrap();
    assert!(keyboard_only.keyboard.is_some() && keyboard_only.pointer.is_none());
    assert!(pointer_only.keyboard.is_none() && pointer_only.pointer.is_some());
    assert!(parse_hid_endpoints(&config, 1, false, false).is_none());

    config[31] = 7; // wMaxPacketSize is too small for the keyboard report.
    let pointer_only = parse_hid_endpoints(&config, 1, true, true).unwrap();
    assert!(pointer_only.keyboard.is_none() && pointer_only.pointer.is_some());

    let mut config = composite_config(2, false);
    config[56] = 0; // The pointer endpoint has an unusable packet size.
    let keyboard_only = parse_hid_endpoints(&config, 1, true, true).unwrap();
    assert!(keyboard_only.keyboard.is_some() && keyboard_only.pointer.is_none());
}

#[test]
fn rejects_duplicate_interfaces_and_endpoint_addresses_after_a_valid_candidate() {
    for (offset, value) in [
        (4, 1),     // bNumInterfaces disagrees with default interfaces.
        (36, 7),    // Both default interfaces claim the same number.
        (38, 2),    // Second interface claims an endpoint beyond the buffer.
        (54, 0x82), // Both active endpoints have the same DCI.
    ] {
        let mut config = composite_config(2, false);
        config[offset] = value;
        assert!(
            parse_hid_endpoints(&config, 1, true, false).is_none(),
            "{offset}"
        );
    }
    let config = composite_config(2, false);
    assert!(parse_hid_endpoints(&config[..58], 1, true, false).is_none());
}

#[test]
fn ignores_endpoint_aliases_in_an_inactive_alternate_setting() {
    let defaults = composite_config(2, false);
    let mut config = [0; 84];
    config[..59].copy_from_slice(&defaults);
    config[2] = config.len() as u8;
    let mut alternate = hid_config(1, 1, 8);
    alternate[12] = 1; // Same keyboard interface and endpoint, alternate setting 1.
    config[59..].copy_from_slice(&alternate[9..]);
    let selected = parse_hid_endpoints(&config, 1, true, true).unwrap();
    assert_eq!(selected.keyboard.unwrap().ep_addr, 0x82);
    assert_eq!(selected.pointer.unwrap().ep_addr, 0x83);
}

#[test]
fn rejects_truncated_or_unusable_keyboard_descriptors() {
    let keyboard = hid_config(1, 1, 8);
    assert!(parse_hid_endpoints(&keyboard[..33], 2, true, true).is_none());
    for (offset, value) in [
        (5, 0),     // zero bConfigurationValue
        (12, 1),    // non-default alternate setting
        (13, 0),    // bNumEndpoints
        (23, 2),    // HID descriptor count exceeds bLength
        (27, 6),    // endpoint bLength
        (29, 0x80), // EP0 is reserved for control
        (29, 2),    // OUT direction
        (30, 2),    // bulk instead of interrupt
        (31, 7),    // boot keyboard report cannot fit
        (31, 9),    // low-speed endpoint maximum 8
        (33, 0),    // invalid interval
    ] {
        let mut invalid = keyboard;
        invalid[offset] = value;
        assert!(
            parse_hid_endpoints(&invalid, 2, true, false).is_none(),
            "{offset}"
        );
    }
}

#[test]
fn transfer_lengths_use_residual_and_reject_invalid_events() {
    assert_eq!(transfer_length(1, 8, 0), Some(8));
    assert_eq!(transfer_length(13, 8, 5), Some(3));
    assert_eq!(transfer_length(13, 8, 9), None);
    assert_eq!(transfer_length(6, 8, 0), None);
}

#[test]
fn command_completion_requires_exact_outstanding_trb_pointer() {
    use super::{
        trb_type, DmaPage, EventConsumer, Trb, XhciError, TRB_CYCLE,
        TRB_TYPE_COMMAND_COMPLETION_EVENT,
    };
    let mut events = [Trb {
        parameter: 0,
        status: 0,
        control: 0,
    }; 2];
    let mut runtime = [0u64; 8];
    let mut consumer = EventConsumer {
        page: DmaPage {
            phys: 0x100000,
            virt: events.as_mut_ptr() as usize,
        },
        interrupter: runtime.as_mut_ptr() as usize,
        index: 0,
        cycle: 1,
    };
    unsafe {
        core::ptr::write_volatile(
            events.as_mut_ptr(),
            Trb {
                parameter: 0x3000,
                status: 1 << 24,
                control: TRB_CYCLE | trb_type(TRB_TYPE_COMMAND_COMPLETION_EVENT) | (1 << 24),
            },
        );
    }
    assert!(matches!(
        consumer.wait_command(0x2000),
        Err(XhciError::InvalidCompletion)
    ));
    unsafe {
        core::ptr::write_volatile(
            events.as_mut_ptr().add(1),
            Trb {
                parameter: 0x4000,
                status: 1 << 24,
                control: TRB_CYCLE | trb_type(TRB_TYPE_COMMAND_COMPLETION_EVENT) | (2 << 24),
            },
        );
    }
    assert!(matches!(consumer.wait_command(0x4000), Ok((2, 1))));
    assert_eq!(consumer.index, 2);
}

#[test]
fn detects_sparse_powered_high_number_root_port() {
    use super::{log_ports, OP_PORTS_BASE, OP_PORT_STRIDE, PORTSC_PORT_POWER as POWER,
        PORTSC_CURRENT_CONNECT_STATUS as CONNECT, PORTSC_PORT_ENABLED as ENABLED};
    let ports = 40u8;
    let mut regs = alloc::vec![0u32; (OP_PORTS_BASE + usize::from(ports) * OP_PORT_STRIDE) / 4];
    let word = |index: usize| (OP_PORTS_BASE + index * OP_PORT_STRIDE) / 4;
    for index in 0..usize::from(ports) { regs[word(index)] = POWER; }
    regs[word(39)] = CONNECT | POWER | ENABLED | (1 << 10);
    assert_eq!(log_ports(regs.as_mut_ptr() as usize, ports), 1);
}

#[test]
fn powered_sparse_high_port_is_visible_without_powering_other_high_ports() {
    use super::{log_ports, root_probe_candidates, OP_PORTS_BASE, OP_PORT_STRIDE,
        PORTSC_PORT_POWER as POWER, PORTSC_CURRENT_CONNECT_STATUS as CONNECT,
        PORTSC_PORT_ENABLED as ENABLED};
    let ports = 40u8;
    let mut regs = alloc::vec![0u32; (OP_PORTS_BASE + usize::from(ports) * OP_PORT_STRIDE) / 4];
    let word = |index: usize| (OP_PORTS_BASE + index * OP_PORT_STRIDE) / 4;
    for index in 0..usize::from(ports) { regs[word(index)] = POWER; }
    regs[word(0)] = 0;
    regs[word(34)] = CONNECT;
    regs[word(39)] = CONNECT | POWER | ENABLED | (1 << 10);
    assert_eq!(log_ports(regs.as_mut_ptr() as usize, ports), 1);
    assert_eq!(regs[word(0)], POWER, "retain old lower-port power-on path");
    assert_eq!(regs[word(34)], CONNECT, "never power high ports");
    let mut selected = root_probe_candidates(ports, |index| regs[word(index)]);
    assert!(matches!(selected.next(), Some(Ok(39))));
    assert!(selected.next().is_none());
}
#[test]
fn root_probe_budget_counts_only_connected_candidates() {
    use super::{root_probe_candidates, MAX_DIRECT_PORT_PROBES,
        PORTSC_PORT_POWER as POWER, PORTSC_CURRENT_CONNECT_STATUS as CONNECT};
    let mut reads = 0usize;
    let mut candidates = root_probe_candidates(255, |_| {
        reads += 1;
        CONNECT | POWER
    });
    for index in 0..MAX_DIRECT_PORT_PROBES {
        assert!(matches!(candidates.next(), Some(Ok(got)) if got == index));
    }
    assert!(candidates.next().is_none());
    drop(candidates);
    assert_eq!(reads, MAX_DIRECT_PORT_PROBES);
}
#[test]
fn invalid_high_port_status_is_not_a_visible_device() {
    use super::{log_ports, root_probe_candidates, XhciError, OP_PORTS_BASE,
        OP_PORT_STRIDE, PORTSC_PORT_POWER as POWER};
    let ports = 40u8;
    let mut regs = alloc::vec![0u32; (OP_PORTS_BASE + usize::from(ports) * OP_PORT_STRIDE) / 4];
    let word = |index: usize| (OP_PORTS_BASE + index * OP_PORT_STRIDE) / 4;
    for index in 0..usize::from(ports) { regs[word(index)] = POWER; }
    regs[word(39)] = u32::MAX;
    assert_eq!(log_ports(regs.as_mut_ptr() as usize, ports), 0);
    assert!(matches!(root_probe_candidates(ports, |index| regs[word(index)]).next(),
        Some(Err(XhciError::RegisterExtent))));
}
