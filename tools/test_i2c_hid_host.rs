extern crate alloc;

#[path = "../kernel/src/drivers/i2c/acpi_hid.rs"]
mod acpi_hid;
#[path = "../kernel/src/drivers/i2c/hid_desc.rs"]
mod hid_desc;
#[path = "../kernel/src/drivers/usb/hid_mouse.rs"]
mod hid_mouse;

mod input {
    pub fn mouse_bounds() -> (i32, i32) {
        unreachable!()
    }

    pub fn push_mouse_absolute(_: i32, _: i32, _: u8, _: i32) {
        unreachable!()
    }

    pub fn push_mouse_relative(_: i32, _: i32, _: u8, _: i32) {
        unreachable!()
    }
}

use acpi_hid::{scan_aml_tables, AmdController, ControllerBinding};
use hid_desc::{parse_ptp_touchpad_report, I2cHidDescriptor, PtpTracker};

const AML_PNP0C50: &[u8] = &[0x0C, 0x41, 0xD0, 0x0C, 0x50];
const AML_PNP0A08: &[u8] = &[0x0C, 0x41, 0xD0, 0x0A, 0x08];
const HID_DSM_UUID: &[u8] = &[
    0xF7, 0xF6, 0xDF, 0x3C, 0x67, 0x42, 0x55, 0x45, 0xAD, 0x05, 0xB3, 0x0A, 0x3D, 0x89, 0x38, 0xDE,
];

fn aml_package(opcode: &[u8], body: &[u8]) -> Vec<u8> {
    let mut bytes = opcode.to_vec();
    if body.len() < 63 {
        bytes.push((body.len() + 1) as u8);
    } else {
        let len = body.len() + 2;
        assert!(len <= 0xFFF);
        bytes.extend_from_slice(&[0x40 | (len & 0x0F) as u8, (len >> 4) as u8]);
    }
    bytes.extend_from_slice(body);
    bytes
}

fn aml_name(name: &[u8; 4], value: &[u8]) -> Vec<u8> {
    [&[0x08], name.as_slice(), value].concat()
}

fn aml_buffer(init: &[u8]) -> Vec<u8> {
    aml_package(
        &[0x11],
        &[&[0x0A, u8::try_from(init.len()).unwrap()], init].concat(),
    )
}

fn aml_crs(descriptors: &[u8]) -> Vec<u8> {
    aml_name(b"_CRS", &aml_buffer(&[descriptors, &[0x79, 0]].concat()))
}

fn aml_device(name: &[u8; 4], terms: &[u8]) -> Vec<u8> {
    aml_package(&[0x5B, 0x82], &[name.as_slice(), terms].concat())
}

fn aml_table(signature: &[u8; 4], terms: &[u8]) -> Vec<u8> {
    let mut table = vec![0; 36];
    table[..4].copy_from_slice(signature);
    table[4..8].copy_from_slice(&((36 + terms.len()) as u32).to_le_bytes());
    table[8] = 2;
    table.extend_from_slice(terms);
    table[9] = 0u8.wrapping_sub(table.iter().copied().fold(0u8, u8::wrapping_add));
    table
}

fn i2c_resource(address: u16, source: &[u8]) -> Vec<u8> {
    let mut descriptor = vec![0x8E];
    descriptor.extend_from_slice(&((15 + source.len()) as u16).to_le_bytes());
    // Revision, source index, I2C, consumer, 7-bit address mode, type revision.
    descriptor.extend_from_slice(&[2, 0, 1, 2, 0, 0, 1]);
    descriptor.extend_from_slice(&6u16.to_le_bytes());
    descriptor.extend_from_slice(&400_000u32.to_le_bytes());
    descriptor.extend_from_slice(&address.to_le_bytes());
    descriptor.extend_from_slice(source);
    descriptor
}

fn hid_dsm(uuid: &[u8], register: u8) -> Vec<u8> {
    let query = aml_package(&[0xA0], &[0x93, 0x6A, 0x00, 0xA4, 0x0A, 0x03]);
    let function = aml_package(&[0xA0], &[0x93, 0x6A, 0x01, 0xA4, 0x0A, register]);
    let dispatch = aml_package(
        &[0xA0],
        &[
            &[0x93, 0x68],
            aml_buffer(uuid).as_slice(),
            &query,
            &function,
        ]
        .concat(),
    );
    aml_package(
        &[0x14],
        &[b"_DSM".as_slice(), &[4], dispatch.as_slice(), &[0xA4, 0]].concat(),
    )
}

fn intel_i2c_root(root_terms: &[u8]) -> Vec<u8> {
    let controller = aml_device(b"I2C1", &aml_name(b"_ADR", &[0x0C, 1, 0, 0x15, 0]));
    let pci = aml_device(
        b"PCI0",
        &[
            aml_name(b"_HID", AML_PNP0A08).as_slice(),
            root_terms,
            &controller,
        ]
        .concat(),
    );
    aml_package(&[0x10], &[b"\\_SB_", pci.as_slice()].concat())
}

fn hid_touchpad(source: &[u8]) -> Vec<u8> {
    aml_device(
        b"TPD0",
        &[
            aml_name(b"_HID", AML_PNP0C50),
            aml_crs(&i2c_resource(0x15, source)),
            hid_dsm(HID_DSM_UUID, 0x20),
        ]
        .concat(),
    )
}

#[test]
fn parses_acpi_eisa_pnp0c50_and_dsm_with_a_full_pci_path() {
    let dsdt = aml_table(b"DSDT", &intel_i2c_root(&[]));
    let ssdt = aml_table(b"SSDT", &hid_touchpad(b"\\_SB.PCI0.I2C1\0"));
    let res = scan_aml_tables(&[ssdt, dsdt]);
    assert_eq!(res.hid_candidates.len(), 1);
    let candidate = &res.hid_candidates[0];
    assert_eq!(candidate.slave_addr, 0x15);
    assert_eq!(candidate.speed_hz, 400_000);
    assert_eq!(candidate.hid_desc_reg, Some(0x20));
    assert_eq!(candidate.resource_source, "\\_SB.PCI0.I2C1");
    assert_eq!(
        candidate.controller,
        Some(ControllerBinding::Pci((0, 21, 1)))
    );
}

fn fixed_memory(base: u32, size: u32) -> Vec<u8> {
    let mut mmio = vec![0x86, 0x09, 0x00, 0x01];
    mmio.extend_from_slice(&base.to_le_bytes());
    mmio.extend_from_slice(&size.to_le_bytes());
    mmio
}

fn amd_controller(hid: &[u8], descriptors: &[u8], properties: &[u8]) -> Vec<u8> {
    aml_device(
        b"I2CA",
        &[
            aml_name(b"_HID", hid).as_slice(),
            &aml_crs(descriptors),
            properties,
        ]
        .concat(),
    )
}

fn system_bus(terms: &[u8]) -> Vec<u8> {
    aml_package(&[0x10], &[b"\\_SB_", terms].concat())
}

#[test]
fn binds_acpi_vendor_hid_to_a_single_amd_controller_by_exact_path() {
    let hid = aml_device(
        b"TPAD",
        &[
            aml_name(b"_HID", b"\x0DMSFT0001\0"),
            aml_crs(&i2c_resource(0x2C, b"\\_SB.I2CA\0")),
            hid_dsm(HID_DSM_UUID, 1),
        ]
        .concat(),
    );

    for (id, kind) in [
        (b"\x0DAMD0010\0".as_slice(), AmdController::Amd0010),
        (b"\x0DAMDI0010\0".as_slice(), AmdController::Amdi0010),
    ] {
        let amd = amd_controller(id, &fixed_memory(0xFEDC_2000, 0x1000), &[]);
        let res = scan_aml_tables(&[
            aml_table(b"DSDT", &system_bus(&amd)),
            aml_table(b"SSDT", &hid),
        ]);
        assert_eq!(res.hid_candidates.len(), 1);
        let candidate = &res.hid_candidates[0];
        assert_eq!(candidate.device_id, "MSFT0001");
        assert_eq!(candidate.slave_addr, 0x2C);
        assert_eq!(candidate.hid_desc_reg, Some(1));
        assert_eq!(
            candidate.controller,
            Some(ControllerBinding::AmdMmio {
                kind,
                base: 0xFEDC_2000,
                length: 0x1000,
            })
        );
    }
}

#[test]
fn leaves_unsafe_or_unresolved_amd_controllers_unbound() {
    let id = b"\x0DAMDI0010\0";
    let mmio = fixed_memory(0xFEDC_2000, 0x1000);
    let controller = amd_controller(id, &mmio, &[]);
    let source = b"\\_SB.I2CA\0";
    for (terms, source) in [
        (controller.clone(), b"\\_SB.I2CB\0".as_slice()),
        (controller.clone(), b"I2CA\0".as_slice()),
        ([controller.clone(), controller].concat(), source),
        (amd_controller(id, &mmio, &aml_name(b"_STA", &[0])), source),
        (
            amd_controller(id, &fixed_memory(0xFEDC_2000, 0x80), &[]),
            source,
        ),
        (
            amd_controller(id, &fixed_memory(0xFEDC_2001, 0x1000), &[]),
            source,
        ),
        (
            amd_controller(id, &[mmio.clone(), mmio.clone()].concat(), &[]),
            source,
        ),
        (amd_controller(b"\x0DAMDI0019\0", &mmio, &[]), source),
    ] {
        let res = scan_aml_tables(&[
            aml_table(b"DSDT", &system_bus(&terms)),
            aml_table(b"SSDT", &hid_touchpad(source)),
        ]);
        assert_eq!(res.hid_candidates.len(), 1);
        assert_eq!(res.hid_candidates[0].controller, None);
    }
}

#[test]
fn detects_oem_hid_with_a_guarded_descriptor_register() {
    let create_oem_device = |uuid| {
        aml_device(
            b"TPD0",
            &[
                aml_name(b"_HID", b"\x0DCUST0001\0"),
                aml_crs(&i2c_resource(0x15, b"\\_SB.PCI0.I2C1\0")),
                hid_dsm(uuid, 0x20),
            ]
            .concat(),
        )
    };
    let controller = aml_table(b"DSDT", &intel_i2c_root(&[]));
    let device = aml_table(b"SSDT", &create_oem_device(HID_DSM_UUID));
    let res = scan_aml_tables(&[controller.clone(), device]);
    let candidate = &res.hid_candidates[0];
    assert_eq!(candidate.device_id, "CUST0001");
    assert_eq!(
        candidate.controller,
        Some(ControllerBinding::Pci((0, 0x15, 1)))
    );
    assert_eq!(candidate.hid_desc_reg, Some(0x20));

    let unknown = aml_table(b"SSDT", &create_oem_device(&[0; 16]));
    assert!(scan_aml_tables(&[controller, unknown])
        .hid_candidates
        .is_empty());
}

#[test]
fn skips_aml_markers_in_buffers_methods_and_other_device_resources() {
    let fake = hid_touchpad(b"\\_SB.PCI0.I2C1\0");
    let opaque = aml_name(b"DATA", &aml_buffer(&fake));
    let method = aml_package(
        &[0x14],
        &[b"MTHD".as_slice(), &[0], fake.as_slice()].concat(),
    );
    let crs = aml_crs(&i2c_resource(0x15, b"\\_SB.PCI0.I2C1\0"));
    let outer = aml_device(
        b"HID0",
        &[
            aml_name(b"_HID", AML_PNP0C50),
            opaque,
            method,
            aml_device(b"CHLD", &crs),
        ]
        .concat(),
    );
    let sibling = aml_device(b"HID1", &crs);

    let res = scan_aml_tables(&[aml_table(b"DSDT", &[outer, sibling].concat())]);
    assert!(res.hid_candidates.is_empty());
}

#[test]
fn parses_pnp0c50_in_cid_package_without_assuming_a_dsm_register() {
    let cid = aml_package(
        &[0x12],
        &[&[2, 0x0D][..], b"OTHERID\0", AML_PNP0C50].concat(),
    );
    let mut wrong_uuid = HID_DSM_UUID.to_vec();
    wrong_uuid[0] ^= 1;
    let hid = aml_device(
        b"TPD0",
        &[
            aml_name(b"_HID", b"\x0DZYX1234\0"),
            aml_name(b"_CID", &cid),
            aml_crs(&i2c_resource(0x15, b"\\_SB.PCI0.I2C1\0")),
            hid_dsm(&wrong_uuid, 0x20),
        ]
        .concat(),
    );
    let vendor_without_dsm = aml_device(
        b"TPD1",
        &[
            aml_name(b"_HID", b"\x0DMSFT0001\0"),
            aml_crs(&i2c_resource(0x16, b"\\_SB.PCI0.I2C1\0")),
        ]
        .concat(),
    );

    let res = scan_aml_tables(&[aml_table(b"DSDT", &[hid, vendor_without_dsm].concat())]);
    assert_eq!(res.hid_candidates.len(), 1);
    assert_eq!(res.hid_candidates[0].device_id, "ZYX1234");
    assert_eq!(res.hid_candidates[0].hid_desc_reg, None);
}

#[test]
fn rejects_incomplete_or_unsupported_i2c_resources() {
    let valid = i2c_resource(0x15, b"\\_SB.PCI0.I2C1\0");
    let mut ten_bit = valid.clone();
    ten_bit[7] = 1;
    let mut producer = valid.clone();
    producer[6] = 0;
    let mut nested = vec![0x84, valid.len() as u8, 0]; // VendorLong descriptor.
    nested.extend_from_slice(&valid);
    let absent_end_tag = aml_name(b"_CRS", &aml_buffer(&valid));
    let missing_source_nul = i2c_resource(0x15, b"\\_SB.PCI0.I2C1");
    let mut short_descriptor = valid.clone();
    short_descriptor[1] += 5;
    for crs in [
        aml_crs(&ten_bit),
        aml_crs(&producer),
        aml_crs(&nested),
        absent_end_tag,
        aml_crs(&missing_source_nul),
        aml_crs(&short_descriptor),
        aml_crs(&[valid.clone(), valid].concat()),
    ] {
        let device = aml_device(b"TPD0", &[aml_name(b"_HID", AML_PNP0C50), crs].concat());
        let res = scan_aml_tables(&[aml_table(b"DSDT", &device)]);
        assert!(res.hid_candidates.is_empty());
    }
}

fn pci_bus_range(minimum: u16, maximum: u16) -> Vec<u8> {
    let mut descriptor = vec![0x88, 0x0D, 0, 2, 0x0C, 0];
    for value in [0, minimum, maximum, 0, maximum - minimum + 1] {
        descriptor.extend_from_slice(&value.to_le_bytes());
    }
    descriptor
}

#[test]
fn leaves_acpi_controller_unresolved_without_a_matching_bus_zero_root() {
    let handle = b"\\_SB.PCI0.I2C1\0";
    let ssdt = aml_table(b"SSDT", &hid_touchpad(handle));
    let root_override = aml_package(
        &[0x10],
        &[
            b"\\\x2E_SB_PCI0".as_slice(),
            aml_name(b"_SEG", &[1]).as_slice(),
        ]
        .concat(),
    );
    let relative_override = aml_package(
        &[0x10],
        &[
            b"\\_SB_".as_slice(),
            aml_package(
                &[0x10],
                &[b"PCI0".as_slice(), aml_name(b"_BBN", &[1]).as_slice()].concat(),
            )
            .as_slice(),
        ]
        .concat(),
    );
    let aliased_segment = [
        b"\x06SEGN_SEG".as_slice(),
        aml_name(b"SEGN", &[1]).as_slice(),
    ]
    .concat();
    let mut duplicate = intel_i2c_root(&[]);
    duplicate.extend_from_slice(&intel_i2c_root(&[]));
    for tables in [
        vec![
            ssdt.clone(),
            aml_table(b"DSDT", &intel_i2c_root(&aml_name(b"_BBN", &[1]))),
        ],
        vec![
            ssdt.clone(),
            aml_table(b"DSDT", &intel_i2c_root(&aliased_segment)),
        ],
        vec![
            ssdt.clone(),
            aml_table(b"DSDT", &intel_i2c_root(&aml_crs(&pci_bus_range(4, 7)))),
        ],
        vec![
            ssdt.clone(),
            aml_table(b"DSDT", &intel_i2c_root(&[])),
            aml_table(b"SSDT", &root_override),
        ],
        vec![
            ssdt.clone(),
            aml_table(b"DSDT", &intel_i2c_root(&[])),
            aml_table(b"SSDT", &relative_override),
        ],
        vec![ssdt, aml_table(b"DSDT", &duplicate)],
        vec![
            aml_table(b"SSDT", &hid_touchpad(b"I2C1\0")),
            aml_table(b"DSDT", &intel_i2c_root(&[])),
        ],
    ] {
        let res = scan_aml_tables(&tables);
        assert_eq!(res.hid_candidates.len(), 1);
        assert_eq!(res.hid_candidates[0].controller, None);
    }
}

#[test]
fn binds_only_enabled_static_acpi_pci_devices() {
    let source = b"\\_SB.PCI0.I2C1\0";
    let root = intel_i2c_root(
        &[
            aml_crs(&pci_bus_range(0, 255)),
            aml_name(b"_SEG", &[0]),
            aml_name(b"_BBN", &[0]),
        ]
        .concat(),
    );
    let dsdt = aml_table(b"DSDT", &root);
    // Absolute qualified Name() extending the controller from a second table.
    let controller_status = |status| {
        [
            b"\x08\\\x2F\x04_SB_PCI0I2C1_STA".as_slice(),
            &[0x0A, status],
        ]
        .concat()
    };
    let ssdt = aml_table(
        b"SSDT",
        &[hid_touchpad(source), controller_status(0x0F)].concat(),
    );
    assert_eq!(
        scan_aml_tables(&[dsdt.clone(), ssdt]).hid_candidates[0].controller,
        Some(ControllerBinding::Pci((0, 21, 1)))
    );

    let ssdt = aml_table(
        b"SSDT",
        &[hid_touchpad(source), controller_status(0)].concat(),
    );
    assert_eq!(
        scan_aml_tables(&[dsdt, ssdt]).hid_candidates[0].controller,
        None
    );
}

#[test]
fn parses_and_validates_i2c_hid_descriptor() {
    let mut raw = [0u8; 30];
    raw[0..2].copy_from_slice(&30u16.to_le_bytes());
    raw[2..4].copy_from_slice(&0x0100u16.to_le_bytes());
    raw[4..6].copy_from_slice(&140u16.to_le_bytes());
    raw[6..8].copy_from_slice(&0x0002u16.to_le_bytes());
    raw[8..10].copy_from_slice(&0x0003u16.to_le_bytes());
    raw[10..12].copy_from_slice(&64u16.to_le_bytes());
    raw[16..18].copy_from_slice(&0x0005u16.to_le_bytes());
    raw[20..22].copy_from_slice(&0x04F3u16.to_le_bytes()); // Elan
    raw[22..24].copy_from_slice(&0x3120u16.to_le_bytes());

    let desc = I2cHidDescriptor::parse(&raw).expect("valid desc");
    assert_eq!(desc.vendor_id, 0x04F3);
    assert_eq!(desc.set_power_cmd(true), [0x05, 0x00, 0x00, 0x08]);
    assert_eq!(desc.reset_cmd(), [0x05, 0x00, 0x00, 0x01]);

    raw[0] = 29;
    assert!(I2cHidDescriptor::parse(&raw).is_none());
}

fn sample_ptp_descriptor() -> Vec<u8> {
    let mut d = Vec::new();
    // Touch Pad Application Collection, Report ID 4, 2 Finger slots + Button + Contact Count
    d.extend_from_slice(&[
        0x05, 0x0D, // Usage Page (Digitizers)
        0x09, 0x05, // Usage (Touch Pad)
        0xA1, 0x01, // Collection (Application)
        0x85, 0x04, //   Report ID (4)
    ]);
    for _ in 0..2 {
        d.extend_from_slice(&[
            0x05, 0x0D, // Usage Page (Digitizers)
            0x09, 0x22, // Usage (Finger)
            0xA1, 0x02, // Collection (Logical)
            0x09, 0x42, //   Usage (Tip Switch)
            0x09, 0x47, //   Usage (Confidence)
            0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x02, 0x81, 0x02, 0x09,
            0x51, //   Usage (Contact ID)
            0x15, 0x00, 0x25, 0x3F, 0x75, 0x06, 0x95, 0x01, 0x81, 0x02, 0x05,
            0x01, //   Usage Page (Generic Desktop)
            0x09, 0x30, //   Usage (X)
            0x15, 0x00, 0x26, 0x00, 0x04, // 0..1024
            0x75, 0x10, 0x95, 0x01, 0x81, 0x02, 0x09, 0x31, //   Usage (Y)
            0x15, 0x00, 0x26, 0x00, 0x04, // 0..1024
            0x75, 0x10, 0x95, 0x01, 0x81, 0x02, 0xC0, // End Collection
        ]);
    }
    d.extend_from_slice(&[
        0x05, 0x0D, 0x09, 0x54, // Contact Count
        0x15, 0x00, 0x25, 0x05, 0x75, 0x04, 0x95, 0x01, 0x81, 0x02, 0x05, 0x09, 0x19, 0x01, 0x29,
        0x01, // Button 1
        0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x01, 0x81, 0x02, 0x75, 0x03, 0x95, 0x01, 0x81,
        0x03, // padding
        0xC0,
    ]);
    d
}

#[test]
fn mouse_mode_selects_the_relative_application_and_checks_the_full_report() {
    let mut desc = sample_ptp_descriptor();
    assert!(hid_mouse::parse_hid_mouse_report(&desc).is_none());
    desc.extend_from_slice(&[
        0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, // Mouse application
        0x85, 0x7F, // Report ID
        0x09, 0x30, 0x09, 0x31, // X and Y
        0x15, 0x81, 0x25, 0x7F, // Logical range
        0x75, 0x08, 0x95, 0x02, 0x81, 0x06, // Relative axes
        0x95, 0x01, 0x81, 0x01, // Trailing constant byte
        0xC0,
    ]);
    let layout = hid_mouse::parse_hid_mouse_report(&desc).unwrap();
    assert_eq!(layout.packet_len(), 4);
    assert_eq!(
        layout.decode_complete_relative_packet(&[0x7F, 0xFE, 3, 0]),
        Some((-2, 3, 0, 0))
    );
    assert!(layout
        .decode_complete_relative_packet(&[0x7F, 0xFE, 3])
        .is_none());
    assert!(layout
        .decode_complete_relative_packet(&[0x7E, 0xFE, 3, 0])
        .is_none());
}

#[test]
fn relative_hid_wheel_normalizes_positive_up_without_touching_motion() {
    let desc = [
        0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, // Mouse application
        0x85, 0x7F, // Report ID
        0x09, 0x30, 0x09, 0x31, 0x09, 0x38, // X, Y, Wheel
        0x15, 0x81, 0x25, 0x7F,
        0x75, 0x08, 0x95, 0x03, 0x81, 0x06,
        0xC0,
    ];
    let layout = hid_mouse::parse_hid_mouse_report(&desc).unwrap();
    assert_eq!(layout.decode_complete_relative_packet(&[0x7F, 0xFE, 3, 1]), Some((-2, 3, 0, -1)));
    assert_eq!(layout.decode_complete_relative_packet(&[0x7F, 0xFE, 3, 0xFF]), Some((-2, 3, 0, 1)));
    assert_eq!(layout.decode_complete_relative_packet(&[0x7F, 0xFE, 3, 0]), Some((-2, 3, 0, 0)));
}

fn encode_ptp_packet(
    f0: Option<(u8, u16, u16)>,
    f1: Option<(u8, u16, u16)>,
    contacts: u8,
    btn: bool,
) -> Vec<u8> {
    let mut pkt = Vec::new();
    pkt.push(0x04); // Report ID
    for f in [f0, f1] {
        if let Some((id, x, y)) = f {
            pkt.push(0x03 | ((id & 0x3F) << 2));
            pkt.extend_from_slice(&x.to_le_bytes());
            pkt.extend_from_slice(&y.to_le_bytes());
        } else {
            pkt.extend_from_slice(&[0; 5]);
        }
    }
    pkt.push((contacts & 0x0F) | if btn { 0x10 } else { 0 });
    pkt
}

#[test]
fn ptp_tracker_handles_glide_two_finger_scroll_and_tap() {
    let desc = sample_ptp_descriptor();
    let layout = parse_ptp_touchpad_report(&desc).expect("ptp layout");
    assert_eq!(layout.report_id, Some(4));
    assert_eq!(layout.slots.len(), 2);

    let mut tracker = PtpTracker::new();
    // Touch down: should NOT emit big jump
    let ev1 = tracker
        .process_packet(
            &layout,
            &encode_ptp_packet(Some((0, 100, 100)), None, 1, false),
            10,
        )
        .unwrap();
    assert_eq!((ev1.dx, ev1.dy, ev1.buttons), (0, 0, 0));

    // Glide right and down
    let ev2 = tracker
        .process_packet(
            &layout,
            &encode_ptp_packet(Some((0, 200, 160)), None, 1, false),
            12,
        )
        .unwrap();
    assert!(ev2.dx > 50 && ev2.dy > 20);

    // Quick tap-and-release within 20 ticks -> tap click pulse!
    let mut tap_tracker = PtpTracker::new();
    tap_tracker
        .process_packet(
            &layout,
            &encode_ptp_packet(Some((0, 300, 300)), None, 1, false),
            100,
        )
        .unwrap();
    let tap_up = tap_tracker
        .process_packet(&layout, &encode_ptp_packet(None, None, 0, false), 108)
        .unwrap();
    assert_eq!(tap_up.buttons, 0x01);
    let rel = tap_tracker.release_tap_if_pending().unwrap();
    assert_eq!(rel.buttons, 0x00);

    // Two-finger vertical drag -> wheel scroll
    let mut scroll_tracker = PtpTracker::new();
    scroll_tracker
        .process_packet(
            &layout,
            &encode_ptp_packet(Some((0, 200, 200)), Some((1, 300, 200)), 2, false),
            200,
        )
        .unwrap();
    let scr = scroll_tracker
        .process_packet(
            &layout,
            &encode_ptp_packet(Some((0, 200, 320)), Some((1, 300, 320)), 2, false),
            205,
        )
        .unwrap();
    assert!(scr.wheel < 0);

    // Two-finger clickpad -> right click
    let rclick = scroll_tracker
        .process_packet(
            &layout,
            &encode_ptp_packet(Some((0, 200, 320)), Some((1, 300, 320)), 2, true),
            206,
        )
        .unwrap();
    assert_eq!(rclick.buttons, 0x02);

    // Lifting one finger while the switch stays pressed keeps the original button down.
    let held = scroll_tracker
        .process_packet(
            &layout,
            &encode_ptp_packet(Some((0, 200, 320)), None, 1, true),
            207,
        )
        .unwrap();
    assert_eq!(held.buttons, 0x02);
}

#[test]
fn ptp_layout_accounts_for_input_earlier_in_the_same_report() {
    let mut desc = vec![
        0x06, 0x00, 0xff, // Vendor usage page.
        0x09, 0x01, 0xa1, 0x01, // Separate Application collection.
        0x85, 0x04, // Same report ID.
        0x75, 0x08, 0x95, 0x01, 0x81, 0x03, // One byte of constant input.
        0xc0,
    ];
    desc.extend(sample_ptp_descriptor());
    let layout = parse_ptp_touchpad_report(&desc).unwrap();
    assert_eq!(layout.slots[0].tip_switch.unwrap().bit_offset, 16);
    assert_eq!(layout.total_bytes, 13);
}

#[test]
fn ptp_layout_rejects_truncation_and_oversized_report_extent() {
    let mut desc = sample_ptp_descriptor();
    desc.pop(); // Missing end of the touchpad application collection.
    assert!(parse_ptp_touchpad_report(&desc).is_none());

    // Two constant inputs leave legal contact usages at an unusable bit offset.
    let mut desc = sample_ptp_descriptor();
    desc.splice(8..8, [0x75, 0xff, 0x95, 0xff, 0x81, 0x03, 0x81, 0x03]);
    assert!(parse_ptp_touchpad_report(&desc).is_none());
}

#[test]
fn ptp_layout_decodes_unsigned_logical_max_for_nonnegative_min() {
    let mut desc = sample_ptp_descriptor();
    let old_max = desc
        .windows(3)
        .position(|window| window == [0x26, 0x00, 0x04])
        .unwrap();
    desc[old_max + 1..old_max + 3].copy_from_slice(&40960u16.to_le_bytes());
    let layout = parse_ptp_touchpad_report(&desc).unwrap();
    assert_eq!(layout.slots[0].x.unwrap().logical_max, 40960);
}

#[test]
fn ptp_layout_excludes_touchscreen_application() {
    let mut desc = sample_ptp_descriptor();
    desc[3] = 0x04; // Digitizers / Touch Screen.
    assert!(parse_ptp_touchpad_report(&desc).is_none());
}

#[test]
fn ptp_tracker_scales_signed_coordinates_across_zero() {
    let mut desc = sample_ptp_descriptor();
    let x_usage = desc
        .windows(4)
        .position(|window| window == [0x09, 0x30, 0x15, 0x00])
        .unwrap();
    desc.splice(
        x_usage + 2..x_usage + 7,
        [0x16, 0x00, 0xf8, 0x26, 0xff, 0x07],
    );
    let layout = parse_ptp_touchpad_report(&desc).unwrap();
    assert_eq!(layout.slots[0].x.unwrap().logical_min, -2048);
    assert_eq!(layout.slots[0].x.unwrap().logical_max, 2047);

    let mut tracker = PtpTracker::new();
    let down = encode_ptp_packet(Some((0, (-100i16) as u16, 100)), None, 1, false);
    let across = encode_ptp_packet(Some((0, 100, 100)), None, 1, false);
    tracker.process_packet(&layout, &down, 10).unwrap();
    let event = tracker.process_packet(&layout, &across, 11).unwrap();
    assert_eq!((event.dx, event.dy), (46, 0));
}

#[test]
fn ptp_tracker_maps_only_the_declared_button_usages() {
    let mut desc = sample_ptp_descriptor();
    let buttons = desc
        .windows(6)
        .position(|window| window == [0x05, 0x09, 0x19, 0x01, 0x29, 0x01])
        .unwrap();
    desc.truncate(buttons);
    desc.extend_from_slice(&[
        0x05, 0x09, // Button page.
        0x0b, 0x01, 0x00, 0x00, 0xff, // Explicit vendor usage before the button range.
        0x19, 0x01, 0x29, 0x02, // Button 1 and 2.
        0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x03, 0x81, 0x02, 0x75, 0x01, 0x95, 0x01, 0x81,
        0x03, 0xc0,
    ]);
    let layout = parse_ptp_touchpad_report(&desc).unwrap();
    let mut tracker = PtpTracker::new();
    let mut packet = encode_ptp_packet(Some((0, 100, 100)), Some((1, 300, 100)), 2, false);
    *packet.last_mut().unwrap() = 0x12;
    assert_eq!(
        tracker
            .process_packet(&layout, &packet, 10)
            .unwrap()
            .buttons,
        0
    );
    *packet.last_mut().unwrap() = 0x22;
    assert_eq!(
        tracker
            .process_packet(&layout, &packet, 11)
            .unwrap()
            .buttons,
        1
    );
    *packet.last_mut().unwrap() = 0x42;
    assert_eq!(
        tracker
            .process_packet(&layout, &packet, 12)
            .unwrap()
            .buttons,
        2
    );
}

#[test]
fn truncated_packet_cannot_turn_tracked_touch_into_a_tap() {
    let layout = parse_ptp_touchpad_report(&sample_ptp_descriptor()).unwrap();
    let mut tracker = PtpTracker::new();
    let down = encode_ptp_packet(Some((0, 300, 300)), None, 1, false);
    tracker.process_packet(&layout, &down, 100).unwrap();
    assert!(tracker.process_packet(&layout, &down[..4], 101).is_none());
    assert!(tracker.release_tap_if_pending().is_none());
    let continued = tracker
        .process_packet(
            &layout,
            &encode_ptp_packet(Some((0, 350, 300)), None, 1, false),
            102,
        )
        .unwrap();
    assert!(continued.dx > 0);
}

#[test]
fn ptp_tracker_distinguishes_contact_ids_with_matching_low_bits() {
    let layout = parse_ptp_touchpad_report(&sample_ptp_descriptor()).unwrap();
    let mut tracker = PtpTracker::new();
    let down = encode_ptp_packet(Some((1, 100, 100)), None, 1, false);
    tracker.process_packet(&layout, &down, 10).unwrap();
    let next = encode_ptp_packet(Some((17, 800, 800)), None, 1, false);
    let event = tracker.process_packet(&layout, &next, 11).unwrap();
    assert_eq!((event.dx, event.dy), (0, 0));
}

#[test]
fn ptp_tracker_ignores_a_contact_whose_confidence_drops() {
    let layout = parse_ptp_touchpad_report(&sample_ptp_descriptor()).unwrap();
    let mut tracker = PtpTracker::new();
    let down = encode_ptp_packet(Some((0, 300, 300)), None, 1, false);
    tracker.process_packet(&layout, &down, 10).unwrap();
    let mut palm = encode_ptp_packet(Some((0, 800, 800)), None, 1, false);
    palm[1] &= !2; // Tip remains set while Confidence is clear.
    let event = tracker.process_packet(&layout, &palm, 11).unwrap();
    assert_eq!((event.dx, event.dy, event.buttons), (0, 0, 0));
    assert!(tracker.release_tap_if_pending().is_none());
}

#[test]
fn releasing_physical_click_and_contact_does_not_generate_a_tap() {
    let layout = parse_ptp_touchpad_report(&sample_ptp_descriptor()).unwrap();
    let mut tracker = PtpTracker::new();
    let down = encode_ptp_packet(Some((0, 300, 300)), None, 1, true);
    assert_eq!(
        tracker.process_packet(&layout, &down, 100).unwrap().buttons,
        1
    );
    let up = encode_ptp_packet(None, None, 0, false);
    assert_eq!(
        tracker.process_packet(&layout, &up, 101).unwrap().buttons,
        0
    );
    assert!(tracker.release_tap_if_pending().is_none());
}
