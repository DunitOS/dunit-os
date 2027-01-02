//! Host-only inventory/format proofs. No register or radio operation.
#[path = "../kernel/src/drivers/wifi/qualcomm_firmware.rs"]
mod qualcomm;
use qualcomm::{inspect, lookup, Detail, Error, Family, Format};
use std::{collections::BTreeSet, path::PathBuf};

const IDS: &[(u16, u16, Family)] = &[
    (0x168c, 0x003c, Family::Ath10k), (0x0777, 0x11ac, Family::Ath10k),
    (0x168c, 0x003e, Family::Ath10k), (0x168c, 0x0041, Family::Ath10k),
    (0x168c, 0x0042, Family::Ath10k), (0x168c, 0x0040, Family::Ath10k),
    (0x168c, 0x0050, Family::Ath10k), (0x168c, 0x0056, Family::Ath10k),
    (0x168c, 0x0046, Family::Ath10k),
    (0x17cb, 0x1101, Family::Ath11k), (0x17cb, 0x1103, Family::Ath11k),
    (0x17cb, 0x1104, Family::Ath11k), (0x17cb, 0x1107, Family::Ath12k),
    (0x17cb, 0x1109, Family::Ath12k),
];
fn header(magic: &[u8]) -> Vec<u8> {
    let mut result = magic.to_vec();
    while result.len() % 4 != 0 { result.push(0x6d); }
    result
}
fn ie(dst: &mut Vec<u8>, id: u32, payload: &[u8]) {
    dst.extend(id.to_le_bytes());
    dst.extend((payload.len() as u32).to_le_bytes());
    dst.extend(payload);
    while dst.len() % 4 != 0 { dst.push(0x77); }
}
fn board(magic: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    ie(&mut body, 0, b"bus=pci,qmi-chip-id=2,qmi-board-id=262");
    ie(&mut body, 0, b"bus=pci,qmi-chip-id=2,qmi-board-id=263");
    ie(&mut body, 1, &[1, 2, 3]);
    let mut bytes = header(magic);
    ie(&mut bytes, 0, &body);
    ie(&mut bytes, 1, &body);
    bytes
}
#[test]
fn exact_pci_family_contracts_and_distinct_firmware_variants() {
    let mut count = 0;
    for &(vendor, device, family) in IDS {
        let c = lookup(vendor, device).unwrap();
        assert_eq!(c.family, family);
        assert!(!c.label.is_empty());
        assert!(!c.family.name().is_empty());
        assert_eq!(c.family.streaming_dma_bits(), if family == Family::Ath11k {36} else {32});
        assert!(c.files.iter().all(|f| f.path.starts_with("/system/firmware/qualcomm/")));
        assert!(lookup(vendor, 0xffff).is_none());
        assert!(lookup(0x8086, device).is_none());
        count += 1;
    }
    assert_eq!(count, 14);
    assert!(lookup(0x168c, 0x1103).is_none());
    assert!(lookup(0x17cb, 0x0042).is_none());
    assert!(lookup(0x168c, 0x0030).is_none()); // ath9k, not ath10k
    let c = lookup(0x17cb, 0x1103).unwrap();
    for name in ["WCN6855/hw2.0", "QCA2066/hw2.1", "QCA6698AQ/hw2.1"] {
        assert!(c.files.iter().any(|f| f.path.contains(name)));
    }
    assert!(c.files.iter().all(|f| !f.path.contains("WCN6855/hw2.1"))); // exact upstream aliases
    assert_eq!(lookup(0x17cb, 0x1109).unwrap().files.iter().filter(|f| f.format == Format::Firmware12).count(), 1);
    assert_eq!(lookup(0x17cb, 0x1107).unwrap().files.iter().filter(|f| f.format == Format::Firmware12).count(), 0);
}
#[test]
fn board_alias_names_and_nonzero_padding_are_bounded_without_selection() {
    for (magic, format) in [
        (&b"QCA-ATH10K-BOARD\0"[..], Format::Board10),
        (&b"QCA-ATH11K-BOARD\0"[..], Format::Board11),
        (&b"QCA-ATH12K-BOARD\0"[..], Format::Board12),
    ] {
        assert_eq!(inspect(&board(magic), format), Ok(Detail::Boards { objects:1, names:2, extra_objects:1, extra_names:2 }));
    }
    assert_eq!(inspect(&board(b"QCA-ATH10K-BOARD\0"), Format::Board11), Err(Error::Header));
}
#[test]
fn rejects_malformed_outer_inner_extents_and_wrong_name_order() {
    let mut b = board(b"QCA-ATH11K-BOARD\0");
    b.pop();
    assert_eq!(inspect(&b, Format::Board11), Err(Error::Truncated));
    let mut b = board(b"QCA-ATH11K-BOARD\0");
    b[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(inspect(&b, Format::Board11), Err(Error::Truncated));
    for (id, name, actual) in [
        (0u32, &b"\0"[..], Error::Name), (0, &b""[..], Error::Name),
        (1, &b"data"[..], Error::Layout), (99, &b"x"[..], Error::Unknown),
    ] {
        let mut inner = Vec::new(); ie(&mut inner, id, name);
        let mut b = header(b"QCA-ATH11K-BOARD\0"); ie(&mut b, 0, &inner);
        assert_eq!(inspect(&b, Format::Board11), Err(actual));
    }
    let mut inner = Vec::new(); ie(&mut inner, 0, b"a"); ie(&mut inner, 1, b"b"); ie(&mut inner, 0, b"late");
    let mut b = header(b"QCA-ATH11K-BOARD\0"); ie(&mut b, 0, &inner);
    assert_eq!(inspect(&b, Format::Board11), Err(Error::Layout));
}
#[test]
fn firmware_envelopes_never_select_an_image() {
    let mut b = header(b"QCA-ATH10K\0"); ie(&mut b, 3, &[1,2,3]); ie(&mut b, 4, &[4]); ie(&mut b, 7, &[5,6]);
    assert_eq!(inspect(&b, Format::Firmware10), Ok(Detail::Firmware { primary:3, secondary:1, extra:2 }));
    assert_eq!(inspect(&b, Format::Firmware12), Err(Error::Header));
    ie(&mut b, 3, &[1]); assert_eq!(inspect(&b, Format::Firmware10), Err(Error::Duplicate));
    let mut b = header(b"QCOM-ATH12K-FW\0"); ie(&mut b, 2, &[1,2,3]);
    assert_eq!(inspect(&b, Format::Firmware12), Err(Error::Layout));
    ie(&mut b, 3, &[4]); ie(&mut b, 4, &[5,6]);
    assert_eq!(inspect(&b, Format::Firmware12), Ok(Detail::Firmware { primary:3, secondary:1, extra:2 }));
    ie(&mut b, 99, &[9]); assert_eq!(inspect(&b, Format::Firmware12), Err(Error::Unknown));
}
#[test]
fn explicit_file_and_record_limits() {
    assert_eq!(inspect(&[], Format::Opaque), Err(Error::Empty));
    assert_eq!(inspect(&[1,2], Format::Opaque), Ok(Detail::Opaque));
    assert_eq!(inspect(&vec![0; 32*1024*1024+1], Format::Opaque), Err(Error::TooLarge));
    let mut inner = Vec::new();
    for _ in 0..4096 { ie(&mut inner, 0, b"name"); }
    ie(&mut inner, 1, b"data");
    let mut b = header(b"QCA-ATH11K-BOARD\0"); ie(&mut b, 0, &inner);
    assert_eq!(inspect(&b, Format::Board11), Err(Error::Records));
}
#[test]
#[ignore = "requires exact hash-verified linux-firmware 20250613 candidate files"]
fn official_candidate_catalogues_and_envelopes() {
    let root = PathBuf::from(std::env::var_os("DUNIT_TEST_QUALCOMM_FIRMWARE_DIR").unwrap());
    let mut paths = BTreeSet::new();
    for &(vendor, device, _) in IDS {
        for f in lookup(vendor,device).unwrap().files {
            let rel = f.path.strip_prefix("/system/firmware/qualcomm/").unwrap();
            if !paths.insert(rel) { continue; }
            let bytes=std::fs::read(root.join(rel)).unwrap();
            let result=inspect(&bytes,f.format).unwrap_or_else(|e| panic!("{rel}: {e:?}"));
            println!("{rel} bytes={} {result:?}",bytes.len());
            match rel {
                "ath11k/WCN6855/hw2.0/board-2.bin" => assert_eq!(result, Detail::Boards{objects:106,names:106,extra_objects:2,extra_names:25}),
                "ath12k/WCN7850/hw2.0/board-2.bin" => assert_eq!(result, Detail::Boards{objects:22,names:61,extra_objects:1,extra_names:1}),
                "ath12k/QCN9274/hw2.0/firmware-2.bin" => assert_eq!(result, Detail::Firmware{primary:7385088,secondary:421880,extra:7585792}),
                "ath10k/QCA6174/hw3.0/firmware-6.bin" => assert_eq!(result, Detail::Firmware{primary:681821,secondary:24429,extra:0}),
                _ => {}
            }
        }
    }
    assert_eq!(paths.len(),38);
}
