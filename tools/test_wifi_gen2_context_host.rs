//! Host validation of the Intel Gen2 context, registers and command exchange.

// Exact kernel hash host glue mirrors the existing MLD MAC fixture.
use std::cell::Cell;
mod sync {
    use std::sync::{Mutex, MutexGuard};
    pub struct SpinLock<T>(Mutex<T>);
    impl<T> SpinLock<T> {
        pub const fn new(value: T) -> Self { Self(Mutex::new(value)) }
        pub fn lock(&self) -> MutexGuard<'_, T> { self.0.lock().unwrap() }
        pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> { self.0.try_lock().ok() }
    }
}
mod clock {
    pub fn monotonic_ns() -> u64 { 100 }
    pub fn realtime() -> Option<(u64,u64)> { Some((1798300000, 0)) }
}
mod memory { pub fn serial_write(_: &str) {} }
struct FmtBuf(String);
impl FmtBuf {
    fn new() -> Self { Self(String::new()) }
    fn push_str(&mut self, s: &str) { self.0.push_str(s); }
    fn push_u64(&mut self, x: u64) { self.0.push_str(&x.to_string()); }
    fn as_str(&self) -> &str { &self.0 }
}
thread_local! { static AVAILABLE: Cell<usize> = const { Cell::new(0) }; }
mod drivers {
    pub mod virtio_rng {
        pub fn try_fill_bytes(out: &mut [u8]) -> usize {
            let n = crate::AVAILABLE.with(|a| a.get()).min(out.len());
            out[..n].fill(0x5a);
            n
        }
    }
}
#[path = "../kernel/src/entropy.rs"]
mod entropy;



#[path = "../kernel/src/drivers/wifi/gen2_phy.rs"]
mod phy;
#[path = "../kernel/src/drivers/wifi/gen2_mld_mac.rs"]
mod mld_mac;
#[path = "../kernel/src/drivers/wifi/gen2_mld_link.rs"]
mod mld_link;
#[path = "../kernel/src/drivers/wifi/gen2_mld_sta.rs"]
mod mld_sta;
#[path = "../kernel/src/drivers/wifi/gen2_tx_complete.rs"]
mod tx_complete;
#[path = "../kernel/src/drivers/wifi/gen2_mld_lifecycle.rs"]
mod mld_lifecycle;

#[path = "../kernel/src/drivers/wifi/gen2_alive.rs"]
mod alive;
#[path = "test_wifi_gen2_command_host.rs"]
mod command_tests;
#[path = "../kernel/src/drivers/wifi/firmware.rs"]
mod firmware;
#[path = "../kernel/src/drivers/wifi/gen2_init.rs"]
mod firmware_init;
#[path = "../kernel/src/drivers/wifi/gen2_command.rs"]
mod gen2_command;
#[path = "../kernel/src/drivers/wifi/gen2_context.rs"]
mod gen2_context;
#[path = "../kernel/src/drivers/wifi/gen2_registers.rs"]
mod gen2_registers;
#[path = "test_wifi_gen2_init_host.rs"]
mod init_tests;
#[path = "../kernel/src/drivers/wifi/gen2_mpdu.rs"]
mod mpdu;
#[path = "../kernel/src/drivers/wifi/gen2_nvm.rs"]
mod nvm;
#[path = "../kernel/src/drivers/wifi/gen2_radio.rs"]
mod radio;
#[path = "../kernel/src/drivers/wifi/gen2_scan.rs"]
mod scan;
#[path = "../kernel/src/drivers/wifi/gen2_scan_run.rs"]
mod scan_run;

use firmware::{Gen2Image, GEN2_DRAM_ENTRIES, GEN2_SECTION_BYTES};
use gen2_command as command;
use gen2_context as context;
use gen2_context::{DramMap, Queues, CONTEXT_BYTES};
use gen2_registers as registers;

fn tlv(out: &mut Vec<u8>, tag: u32, data: &[u8]) {
    out.extend(tag.to_le_bytes());
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

fn section(out: &mut Vec<u8>, address: u32, data: &[u8]) {
    let mut encoded = Vec::from(address.to_le_bytes());
    encoded.extend(data);
    tlv(out, 19, &encoded);
}

fn image(lmac_count: usize, lmac_bytes: usize, phy_config: Option<u32>, alive: u8) -> Vec<u8> {
    let mut out = vec![0; 88];
    out[4..8].copy_from_slice(&0x0a4c_5749u32.to_le_bytes());
    out[72..76].copy_from_slice(&77u32.to_le_bytes());
    out[76..80].copy_from_slice(&1u32.to_le_bytes());
    tlv(&mut out, 27, &2u32.to_le_bytes());
    tlv(&mut out, 32, &4096u32.to_le_bytes());
    tlv(&mut out, 36, &[77, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
    if let Some(phy_config) = phy_config {
        tlv(&mut out, 23, &phy_config.to_le_bytes());
    }
    tlv(&mut out, 48, &[0x0a, 3, 2, 0, 1, 0, 99, alive]);
    let data = vec![0x11; lmac_bytes];
    for index in 0..lmac_count {
        section(&mut out, (index * 0x1_0000) as u32, &data);
    }
    section(&mut out, 0xffff_cccc, &[0; 4]);
    section(&mut out, 0xc088_0000, &[0x22; 4]);
    section(&mut out, 0xaaaa_bbbb, &[0; 4]);
    section(&mut out, 0, &[0x33; 4]);
    section(&mut out, 0x0100_0000, &[0x44; 4096]);
    out
}

#[test]
fn gen2_exports_borrowed_sections_in_device_order() {
    let bytes = image(1, 4, Some(0x0033_0018), 6);
    let inspected = firmware::inspect(&bytes, 77, firmware::Layout::Unified).unwrap();
    assert_eq!(inspected.runtime_sections, 2);
    let sections = firmware::gen2_sections(&bytes, 77).unwrap();
    assert_eq!(sections.phy_config(), 0x0033_0018);
    assert!(!sections.nvm_v4());
    assert!(!sections.lar_supported());
    assert!(!sections.supports_passive_scan());
    let expected = [
        (Gen2Image::Lmac, 0x11, 4),
        (Gen2Image::Umac, 0x22, 4),
        (Gen2Image::Virtual, 0x33, 4),
        (Gen2Image::Virtual, 0x44, 4096),
    ];
    let sections: Vec<_> = sections.collect();
    assert_eq!(sections.len(), expected.len());
    for (section, (image, value, length)) in sections.into_iter().zip(expected) {
        assert_eq!(section.image, image);
        assert_eq!(section.data.len(), length);
        assert!(section.data.iter().all(|&byte| byte == value));
        assert!(bytes.as_ptr_range().contains(&section.data.as_ptr()));
    }
}

fn scan_metadata() -> Vec<u8> {
    let mut bytes = image(1, 4, Some(0x0033_0018), 6);
    tlv(&mut bytes, 31, &67u32.to_le_bytes());
    for (kind, word, flags) in [
        (29, 0u32, 0x200u32),
        (29, 1, 0x0501_0001),
        (30, 0, 0x6),
        (30, 1, 0x0004_0020),
        (30, 2, 0x0200_0c08),
    ] {
        let mut record = [0; 8];
        record[..4].copy_from_slice(&word.to_le_bytes());
        record[4..].copy_from_slice(&flags.to_le_bytes());
        tlv(&mut bytes, kind, &record);
    }
    bytes
}

const SCAN_TEST_VERSIONS: [[u8;4];10] = [
        [0x98, 1, 1, 0],
        [0x9b, 1, 6, 0],
        [1, 2, 2, 0],
        [4, 4, 1, 0],
        [0x77, 1, 6, 0],
        [0xc8, 1, 1, 5],
        [0x0c, 1, 5, 0],
        [0xd2, 1, 4, 0],
        [0x0d, 1, 15, 0],
        [0xc1, 0, 99, 4],
    ];

#[test]
fn scan_requires_the_matching_firmware_protocol() {
    let mut bytes=scan_metadata();
    let versions=SCAN_TEST_VERSIONS;
    let mut incomplete = bytes.clone();
    tlv(&mut incomplete, 48, versions[..9].as_flattened());
    let mut incompatible = bytes.clone();
    let mut wrong_version = versions;
    wrong_version[8][2] = 16;
    tlv(&mut incompatible, 48, wrong_version.as_flattened());
    tlv(&mut bytes, 48, versions.as_flattened());
    assert!(firmware::gen2_sections(&bytes, 77)
        .unwrap()
        .supports_passive_scan());
    let mut duplicate = bytes.clone();
    tlv(&mut duplicate, 48, &versions[0]);
    let mut requires_dqa = bytes;
    tlv(&mut requires_dqa, 30, &[0, 0, 0, 0, 0, 0x10, 0, 0]);
    for candidate in [incomplete, incompatible, duplicate, requires_dqa] {
        assert!(!firmware::gen2_sections(&candidate, 77)
            .unwrap()
            .supports_passive_scan());
    }
}

#[test]
fn station_phy_layout_is_narrow_read_only_metadata() {
    use firmware::PhyLayoutWitness::V4WideSingleLmacRlc2;
    let mut base=scan_metadata();
    tlv(&mut base,48,SCAN_TEST_VERSIONS.as_flattened());
    // Capability 48 = word 1 bit 16. The existing passive-scan gate is unchanged.
    let mut wide=base.clone();
    tlv(&mut wide,30,&[1,0,0,0,0,0,1,0]);
    let exact=[0x08,1,4,0,0x08,5,2,0];
    let mut accepted=wide.clone();tlv(&mut accepted,48,&exact);
    let mut sections=firmware::gen2_sections(&accepted,77).unwrap();
    assert!(sections.supports_passive_scan());
    assert_eq!(sections.phy_layout_witness(),Some(V4WideSingleLmacRlc2));
    while sections.next().is_some() {}
    assert_eq!(sections.phy_layout_witness(),Some(V4WideSingleLmacRlc2));

    let mut no_uhb=base;tlv(&mut no_uhb,48,&exact);
    let mut cdb=accepted.clone();tlv(&mut cdb,30,&[1,0,0,0,0,1,0,0]);
    let mut duplicate=accepted.clone();tlv(&mut duplicate,48,&exact[..4]);
    let mut duplicate_rlc=accepted.clone();tlv(&mut duplicate_rlc,48,&exact[4..]);
    let mut no_scan=scan_metadata();tlv(&mut no_scan,30,&[1,0,0,0,0,0,1,0]);tlv(&mut no_scan,48,&exact);
    for candidate in [no_uhb,cdb,duplicate,duplicate_rlc,no_scan] {
        assert_eq!(firmware::gen2_sections(&candidate,77).unwrap().phy_layout_witness(),None);
    }
    for (phy,rlc) in [(0,2),(2,2),(3,2),(5,2),(6,2),(99,2),(4,0),(4,1),(4,3),(4,99)] {
        let mut candidate=wide.clone();tlv(&mut candidate,48,&[0x08,1,phy,0,0x08,5,rlc,0]);
        assert_eq!(firmware::gen2_sections(&candidate,77).unwrap().phy_layout_witness(),None);
    }
    for records in [&exact[..4],&exact[4..],&[0x08,0,4,0,0x08,5,2,0][..]] {
        let mut candidate=wide.clone();tlv(&mut candidate,48,records);
        assert_eq!(firmware::gen2_sections(&candidate,77).unwrap().phy_layout_witness(),None);
    }
}

#[test]
fn gen2_rejects_incompatible_metadata_and_unrepresentable_maps() {
    use firmware::Error;

    let accepted = image(1, 4, Some(1), 6);
    assert_eq!(
        firmware::gen2_sections(&accepted, 89).err(),
        Some(Error::Version)
    );
    for (bytecode, expected) in [
        (image(1, 4, None, 6), Error::Metadata),
        (image(1, 4, Some(1), 5), Error::Version),
        (image(GEN2_DRAM_ENTRIES + 1, 4, Some(1), 6), Error::Layout),
        (image(1, GEN2_SECTION_BYTES + 1, Some(1), 6), Error::Section),
    ] {
        assert_eq!(firmware::gen2_sections(&bytecode, 77).err(), Some(expected));
    }

    let mut duplicate = accepted.clone();
    tlv(&mut duplicate, 48, &[1, 0, 99, 6]);
    assert_eq!(
        firmware::gen2_sections(&duplicate, 77).err(),
        Some(Error::Metadata)
    );
    let mut malformed = accepted;
    tlv(&mut malformed, 48, &[1, 0, 99]);
    assert_eq!(
        firmware::gen2_sections(&malformed, 77).err(),
        Some(Error::Metadata)
    );
}

fn queues() -> Queues {
    Queues {
        free_rbd: 0x1000,
        used_rbd: 0x2000,
        rbd_status: 0x2800,
        command: 0x3000,
    }
}

fn dram_map() -> DramMap {
    let mut map = DramMap::new();
    map.push(Gen2Image::Lmac, 0x1_0000, 4096).unwrap();
    map.push(Gen2Image::Umac, 0x2_0000, 4096).unwrap();
    map.push(Gen2Image::Virtual, 0x3_0000, 1656).unwrap();
    map.push(Gen2Image::Virtual, 0x3_1000, 32768).unwrap();
    map
}

#[test]
fn context_v0_matches_offsets_flags_lengths_and_zero_fields() {
    let mut page = [0xff; 4096];
    gen2_context::write(&mut page, 0x331, queues(), &dram_map()).unwrap();
    let mut expected = [0; CONTEXT_BYTES];
    expected[..6].copy_from_slice(&[0x31, 0x03, 0, 0, 0xc0, 0x01]);
    expected[8..12].copy_from_slice(&[0x90, 0x09, 0, 0]);
    expected[0x38] = 2;
    for (offset, address) in [
        (0x18, 0x1000u64),
        (0x20, 0x2000),
        (0x28, 0x2800),
        (0x30, 0x3000),
        (0xc0, 0x2_0000),
        (0x2c0, 0x1_0000),
        (0x4c0, 0x3_0000),
        (0x4c8, 0x3_1000),
    ] {
        expected[offset..offset + 8].copy_from_slice(&address.to_le_bytes());
    }
    assert_eq!(page[..CONTEXT_BYTES], expected);
    assert!(page[CONTEXT_BYTES..].iter().all(|&byte| byte == 0xff));
}

#[test]
fn context_rejects_overlapping_misaligned_and_cross_4g_dma() {
    use gen2_context::Error;

    let mut page = [0xa5; CONTEXT_BYTES];
    let mut map = dram_map();
    assert_eq!(
        map.push(Gen2Image::Lmac, 0x3_2000, 4096),
        Err(Error::DmaOverlap)
    );
    assert_eq!(
        map.push(Gen2Image::Lmac, 0x1_0001, 1),
        Err(Error::DmaAddress)
    );
    assert_eq!(
        map.push(Gen2Image::Lmac, 0xffff_f000, 4097),
        Err(Error::DmaAddress)
    );
    assert_eq!(map.push(Gen2Image::Lmac, 0xffff_f000, 4096), Ok(()));
    assert_eq!(
        map.push(Gen2Image::Lmac, 0x4_0000, 0),
        Err(Error::SectionSize)
    );

    let alias = Queues {
        rbd_status: 0x1_0000,
        ..queues()
    };
    assert_eq!(
        gen2_context::write(&mut page, 0x331, alias, &map),
        Err(Error::DmaOverlap)
    );
    let alias = Queues {
        used_rbd: 0x1f00,
        ..queues()
    };
    assert_eq!(
        gen2_context::write(&mut page, 0x331, alias, &map),
        Err(Error::DmaOverlap)
    );
    let unaligned = Queues {
        command: 0x3001,
        ..queues()
    };
    assert_eq!(
        gen2_context::write(&mut page, 0x331, unaligned, &map),
        Err(Error::DmaAddress)
    );
    assert_eq!(
        gen2_context::write(&mut page, 0, queues(), &map),
        Err(Error::HardwareRevision)
    );
    assert_eq!(
        gen2_context::write(&mut page, 0x331, queues(), &DramMap::new()),
        Err(Error::SectionCount)
    );
    assert!(page.iter().all(|&byte| byte == 0xa5));
}
