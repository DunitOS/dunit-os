//! Host fixtures for Intel 22000 NVM commands and responses.

#[path = "../kernel/src/drivers/wifi/gen2_nvm.rs"]
mod nvm;

use nvm::{parse_info, read_mac, Error};

fn set_u32(response: &mut [u8], offset: usize, value: u32) {
    response[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

#[test]
fn unified_init_has_the_expected_command_ids_and_payloads() {
    let cases = [
        (nvm::INIT_CONFIG, 0x02, 0x03, [2, 0, 0, 0]),
        (nvm::NVM_COMPLETE, 0x0c, 0x00, [0; 4]),
        (nvm::GET_INFO, 0x0c, 0x02, [0; 4]),
    ];
    for (command, group, opcode, payload) in cases {
        assert_eq!((command.group, command.opcode), (group, opcode));
        assert_eq!(command.payload, payload);
    }
    assert_eq!(
        (nvm::INIT_COMPLETE_GROUP, nvm::INIT_COMPLETE_OPCODE),
        (0, 4)
    );
}

#[test]
fn parses_v4_fields_and_extended_channel_order() {
    let mut response = [0; 468];
    response[..8].copy_from_slice(&[1, 0, 0, 0, 0x17, 0x0a, 3, 2]);
    set_u32(&mut response, 8, 0x1f);
    set_u32(&mut response, 12, 0x03);
    set_u32(&mut response, 16, 0x02);
    set_u32(&mut response, 20, 1);
    set_u32(&mut response, 24, 4);
    for (slot, flags) in [
        (0, 0x109),
        (14, 0x109),
        (22, 0x100),
        (30, 0x8001_0111),
        (51, 1),
    ] {
        set_u32(&mut response, 28 + slot * 4, flags);
    }

    let info = parse_info(&response, true, true).unwrap();
    assert!(info.empty_otp);
    assert_eq!(info.nvm_version, 0x0a17);
    assert_eq!((info.board_type, info.n_hw_addrs), (3, 2));
    assert_eq!(info.mac_flags, 0x1f);
    assert_eq!((info.tx_chains, info.rx_chains), (3, 2));
    assert!(info.lar_enabled);
    assert_eq!(
        info.nvm_channels().collect::<Vec<_>>(),
        [(1, 0x109), (36, 0x109), (100, 0x8001_0111)]
    );
}

#[test]
fn parses_v3_and_checks_mac_sku_band_and_lar_capability() {
    let mut response = [0; 128];
    set_u32(&mut response, 8, 2);
    set_u32(&mut response, 20, 1);
    response[24..26].copy_from_slice(&0x109u16.to_le_bytes());
    response[124..126].copy_from_slice(&0x111u16.to_le_bytes());
    response[126..128].copy_from_slice(&0x109u16.to_le_bytes());
    let info = parse_info(&response, false, false).unwrap();
    assert!(!info.empty_otp);
    assert!(!info.lar_enabled);
    assert_eq!(info.nvm_channels().collect::<Vec<_>>(), [(181, 0x111)]);
}

#[test]
fn validates_reported_channel_count_and_response_lengths() {
    let mut response = [0; nvm::MAX_INFO_BYTES];
    set_u32(&mut response, 8, 3);
    set_u32(&mut response, 24, 2);
    set_u32(&mut response, 28, 1);
    set_u32(&mut response, 32, 1);
    let info = parse_info(&response, true, true).unwrap();
    assert_eq!(info.nvm_channels().collect::<Vec<_>>(), [(1, 1), (2, 1)]);

    set_u32(&mut response, 24, 111);
    assert_eq!(
        parse_info(&response, true, true).err(),
        Some(Error::ChannelCount(111))
    );
    for length in [0, 127, 128, 467] {
        assert_eq!(
            parse_info(&response[..length], true, true).err(),
            Some(Error::Length(length))
        );
    }
    assert_eq!(
        parse_info(&response, false, false).err(),
        Some(Error::Length(468))
    );
}

#[test]
fn prefers_oem_strap_mac_and_decodes_register_bytes() {
    let mac = read_mac(|offset| match offset {
        0x388 => 0x12_34_56_78,
        0x38c => 0xf0_f1_9a_bc,
        _ => panic!("unexpected CSR access {offset:#x}"),
    });
    assert_eq!(mac, Ok([0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc]));
}

#[test]
fn falls_back_to_otp_and_rejects_invalid_addresses() {
    for (high, low) in [
        (0, 0),
        (u32::MAX, 0),
        (0x01_00_5e_00, 0),
        (0x02_cc_aa_ff, 0xee_00),
        (0x12_34_56_78, u32::MAX),
    ] {
        let mac = read_mac(|offset| match offset {
            0x388 => high,
            0x38c => low,
            0x380 => 0x02_10_20_30,
            0x384 => 0x40_50,
            _ => panic!("unexpected CSR access {offset:#x}"),
        });
        assert_eq!(mac, Ok([2, 0x10, 0x20, 0x30, 0x40, 0x50]));
    }
    assert_eq!(read_mac(|_| u32::MAX), Err(Error::MacAddress));
    assert_eq!(read_mac(|_| 0), Err(Error::MacAddress));
}
