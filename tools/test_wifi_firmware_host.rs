//! Run the boot inventory against host PCI and archive fixtures.

use std::{collections::BTreeSet, fs, path::PathBuf, process::Command};

#[path = "../kernel/src/drivers/wifi/firmware.rs"]
mod firmware;
#[path = "../kernel/src/drivers/wifi/gen2_context.rs"]
mod gen2_context;
#[path = "../kernel/src/drivers/wifi/intel_csr.rs"]
mod intel_csr;
#[path = "../kernel/src/drivers/wifi/profiles.rs"]
mod profiles;
#[path = "../kernel/src/drivers/wifi/qualcomm_firmware.rs"]
mod qualcomm_firmware;
#[path = "../kernel/src/drivers/wifi.rs"]
mod wifi;

use firmware::{inspect, Error, Layout};

mod drivers {
    pub mod pci {
        pub const TY_BAR: usize = 0xf10a_0000;
        pub const SO_BAR: usize = 0x1_f100_0000;
        pub const QU_BAR: usize = 0xf102_0000;
        pub const QUZ_BAR: usize = 0xf104_0000;
        pub const INVALID_CSR_BAR: usize = 0xf106_0000;
        pub const FAILED_MAPPING_BAR: usize = 0xf108_0000;

        #[derive(Clone, Copy)]
        pub struct Capabilities {
            pub first_pointer: u8,
        }

        #[derive(Clone, Copy)]
        pub struct PciDevice {
            pub bus: u8,
            pub device: u8,
            pub function: u8,
            pub vendor_id: u16,
            pub device_id: u16,
            pub class_code: u8,
            pub subclass: u8,
            pub header_type: u8,
            pub capabilities: Capabilities,
        }

        #[allow(dead_code)]
        pub enum PciBar {
            None,
            Memory32(u32),
            Memory64(u64),
            Io(u32),
        }

        pub fn fixture_device(
            device: u8,
            vendor_id: u16,
            device_id: u16,
            subclass: u8,
        ) -> PciDevice {
            PciDevice {
                bus: 0,
                device,
                function: 3,
                vendor_id,
                device_id,
                class_code: 0x02,
                subclass,
                header_type: 0x80,
                capabilities: Capabilities {
                    first_pointer: 0x40,
                },
            }
        }

        pub fn for_each_device(mut callback: impl FnMut(PciDevice)) {
            for (device, vendor_id, device_id, subclass) in [
                (0x0f, 0x8086, 0x2725, 0x80),
                (0x14, 0x8086, 0x51f0, 0x80),
                (0x15, 0x8086, 0x51f1, 0x80),
                (0x16, 0x14c3, 0x0608, 0x80),
                (0x17, 0x8086, 0x100e, 0x00),
                (0x18, 0x8086, 0xa0f0, 0x80),
                (0x19, 0x8086, 0xa0f0, 0x80),
                (0x10, 0x10ec, 0xb852, 0x80),
                (0x11, 0x168c, 0x0042, 0x80),
                (0x12, 0x17cb, 0x1103, 0x80),
                (0x13, 0x14c3, 0x7925, 0x80),
                (0x20, 0x14c3, 0x0616, 0x80),
            ] {
                callback(fixture_device(device, vendor_id, device_id, subclass));
            }
        }

        pub fn command(device: PciDevice) -> u16 {
            assert_eq!(device.vendor_id, 0x8086);
            assert_ne!(device.device_id, 0x100e);
            match device.device {
                0x1a => 0,
                0x1b => u16::MAX,
                _ => 2,
            }
        }

        pub fn read_bar_decoded(device: PciDevice, index: u8) -> PciBar {
            assert_eq!(index, 0);
            match device.device {
                0x0f => PciBar::Memory32(TY_BAR as u32),
                0x14 => PciBar::Memory64(SO_BAR as u64),
                0x18 => PciBar::Memory32(QU_BAR as u32),
                0x19 => PciBar::Memory32(QUZ_BAR as u32),
                0x1e => PciBar::Memory32(INVALID_CSR_BAR as u32),
                0x1f => PciBar::Memory32(FAILED_MAPPING_BAR as u32),
                _ => panic!("unexpected BAR decode for PCI device {:02x}", device.device),
            }
        }

        pub fn read_assigned_memory_bar(device: PciDevice, index: u8) -> Option<PciBar> {
            assert_eq!(device.vendor_id, 0x10ec);
            assert_eq!(index, 2);
            Some(PciBar::Memory32(0xf10a_0000))
        }

        pub fn read_config(_bus: u8, device: u8, _function: u8, offset: u8) -> u32 {
            assert_ne!(device, 0x17, "wired devices must not be probed");
            if device == 0x10 {
                return match offset {
                    0x00 => 0xb852_10ec,
                    0x04 => 0x0010_0002,
                    0x08 => 0x0280_0001,
                    0x0c => 0x0080_0000,
                    0x2c => 0x0001_1462,
                    0x34 => 0x40,
                    0x40 => 0x01,
                    0x44 => 0,
                    _ => panic!("unexpected Realtek config read at {offset:02x}"),
                };
            }
            match offset {
                0x08 => 0x0280_0001,
                0x2c => match device {
                    0x0f => 0x0020_8086,
                    0x14 | 0x18 | 0x19 => 0x0074_8086,
                    0x15 => 0x0094_8086,
                    0x16 => 0xe0c7_105b,
                    0x20 => 0x0001_1462,
                    0x10..=0x13 => 0x0001_1462,
                    0x1a => 0x0084_8086,
                    _ => unreachable!(),
                },
                0x40 => match device {
                    0x0f | 0x14 | 0x15 | 0x18 | 0x19 | 0x1d | 0x1e | 0x1f => 0x01,
                    0x1c => 0x4005,
                    _ => panic!("unexpected capability read for PCI device {device:02x}"),
                },
                0x44 => match device {
                    0x15 => 3,
                    0x0f | 0x14 | 0x18 | 0x19 | 0x1d | 0x1e | 0x1f => 0,
                    _ => panic!("unexpected power state read for PCI device {device:02x}"),
                },
                0x10 => match device {
                    0x0f => TY_BAR as u32,
                    0x14 => SO_BAR as u32 | 4,
                    0x18 => QU_BAR as u32,
                    0x19 => QUZ_BAR as u32,
                    0x1d => 0x0101,
                    0x1e => INVALID_CSR_BAR as u32,
                    0x1f => FAILED_MAPPING_BAR as u32,
                    _ => panic!("unexpected BAR read for PCI device {device:02x}"),
                },
                _ => panic!("unexpected PCI read at {offset:02x}"),
            }
        }
    }
}

mod memory {
    pub mod vmm {
        use crate::drivers::pci::{FAILED_MAPPING_BAR, INVALID_CSR_BAR, QUZ_BAR, QU_BAR, SO_BAR, TY_BAR};
        use std::cell::Cell;

        const fn register_page(hw_rev: u32, hw_rf_id: u32) -> [u32; 1024] {
            let mut page = [0; 1024];
            page[0x28 / 4] = hw_rev;
            page[0x9c / 4] = hw_rf_id;
            page
        }

        static TY_CSR: [u32; 1024] = register_page(0x420, 0x10_d000);
        static SO_CSR: [u32; 1024] = register_page(0x370, 0x10_a100);
        static QU_CSR: [u32; 1024] = register_page(0x332, 0x10_a100);
        static QUZ_CSR: [u32; 1024] = register_page(0x351, 0);
        static INVALID_CSR: [u32; 1024] = register_page(u32::MAX, u32::MAX);

        thread_local! {
            static MAPPED: Cell<Option<usize>> = const { Cell::new(None) };
        }

        pub fn map_mmio_region(physical: usize, length: usize) -> Option<usize> {
            assert_eq!(length, 4096);
            let page = match physical {
                TY_BAR => &TY_CSR,
                SO_BAR => &SO_CSR,
                QU_BAR => &QU_CSR,
                QUZ_BAR => &QUZ_CSR,
                INVALID_CSR_BAR => &INVALID_CSR,
                FAILED_MAPPING_BAR => return None,
                _ => panic!("unexpected CSR mapping at {physical:x}"),
            };
            let base = page.as_ptr() as usize;
            assert_eq!(MAPPED.replace(Some(base)), None);
            Some(base)
        }

        pub fn unmap_mmio_region(base: usize, length: usize) -> bool {
            assert_eq!(length, 4096);
            assert_eq!(MAPPED.replace(None), Some(base));
            true
        }

        pub fn assert_unmapped() {
            assert_eq!(MAPPED.get(), None);
        }
    }
}

mod initrd {
    use std::sync::OnceLock;

    pub struct File {
        pub name: String,
        pub data: &'static [u8],
    }

    pub struct Initrd(pub Vec<File>);

    impl Initrd {
        pub fn entries(&self) -> &[File] {
            &self.0
        }
    }

    pub static ARCHIVE: OnceLock<Initrd> = OnceLock::new();

    pub fn get_initrd() -> Option<&'static Initrd> {
        ARCHIVE.get()
    }
}

mod serial {
    use std::{fmt::Write, sync::Mutex};

    pub static LOG: Mutex<String> = Mutex::new(String::new());

    pub fn write_record(write: impl FnOnce(&mut dyn Write)) {
        write(&mut *LOG.lock().unwrap());
    }
}

const BUILD: u32 = 0x0abc_def0;
const CPU_SEPARATOR: u32 = 0xffff_cccc;
const PAGING_SEPARATOR: u32 = 0xaaaa_bbbb;

fn append_tlv(bytes: &mut Vec<u8>, kind: u32, body: &[u8]) {
    bytes.extend_from_slice(&kind.to_le_bytes());
    bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
    bytes.extend_from_slice(body);
    bytes.resize(bytes.len().next_multiple_of(4), 0);
}

fn header(api: u32) -> Vec<u8> {
    let mut bytes = vec![0; 88];
    bytes[4..8].copy_from_slice(&0x0a4c_5749u32.to_le_bytes());
    bytes[72..76].copy_from_slice(&api.to_le_bytes());
    bytes[76..80].copy_from_slice(&BUILD.to_le_bytes());
    bytes
}

fn metadata(bytes: &mut Vec<u8>, api: u32, paging_bytes: u32) {
    append_tlv(bytes, 27, &2u32.to_le_bytes());
    append_tlv(bytes, 32, &paging_bytes.to_le_bytes());
    let version = [api.to_le_bytes(), BUILD.to_le_bytes(), 0u32.to_le_bytes()].concat();
    append_tlv(bytes, 36, &version);
}

fn append_section(bytes: &mut Vec<u8>, kind: u32, address: u32, payload: &[u8]) {
    let mut section = address.to_le_bytes().to_vec();
    section.extend_from_slice(payload);
    append_tlv(bytes, kind, &section);
}

fn append_runtime(bytes: &mut Vec<u8>, paging_size: usize) {
    append_section(bytes, 19, 0x0040_0000, &[6, 0, 0, 0]);
    append_section(bytes, 19, CPU_SEPARATOR, &[0; 4]);
    append_section(bytes, 19, 0x8040_0000, &[6, 0, 0, 0]);
    append_section(bytes, 19, PAGING_SEPARATOR, &[0; 4]);
    append_section(bytes, 19, 0, &[6, 0, 0, 0]);
    append_section(bytes, 19, 0x0100_0000, &vec![0; paging_size]);
}

fn image(api: u32, layout: Layout) -> Vec<u8> {
    let mut bytes = header(api);
    metadata(&mut bytes, api, 4096);
    append_tlv(&mut bytes, 0x10_0001, &[1, 2, 3]);
    append_runtime(&mut bytes, 4096);
    if layout == Layout::SeparateInit {
        append_section(&mut bytes, 19, CPU_SEPARATOR, &[0; 4]);
        append_section(&mut bytes, 20, 0x0040_0000, &[6, 0, 0, 0]);
    }
    bytes
}

#[test]
fn accepts_unified_and_separate_init_containers() {
    for (api, layout) in [
        (46, Layout::SeparateInit),
        (77, Layout::Unified),
        (89, Layout::Unified),
    ] {
        let info = inspect(&image(api, layout), api, layout).unwrap();
        assert_eq!(info.api, api);
        assert_eq!(info.build, BUILD);
        assert_eq!(info.runtime_sections, 2);
        assert_eq!(
            info.init_sections,
            usize::from(layout == Layout::SeparateInit)
        );
        assert_eq!(info.paging_bytes, 4096);
    }
}

#[test]
fn rejects_versions_headers_and_malformed_metadata() {
    let mut bytes = image(77, Layout::Unified);
    assert_eq!(inspect(&bytes, 89, Layout::Unified), Err(Error::Version));
    bytes[0] = 1;
    assert_eq!(inspect(&bytes, 77, Layout::Unified), Err(Error::Header));
    bytes[0] = 0;

    append_tlv(&mut bytes, 27, &2u32.to_le_bytes());
    assert_eq!(inspect(&bytes, 77, Layout::Unified), Err(Error::Metadata));
}

#[test]
fn bounds_input_records_sections_and_padded_reads() {
    let long = vec![0; 4 * 1024 * 1024 + 1];
    assert_eq!(inspect(&long, 77, Layout::Unified), Err(Error::TooLarge));
    assert_eq!(
        inspect(&long[..87], 77, Layout::Unified),
        Err(Error::Truncated)
    );

    let valid = image(77, Layout::Unified);
    let mut truncated = valid.clone();
    append_tlv(&mut truncated, 0x10_0001, &[1, 2, 3]);
    truncated.pop();
    assert_eq!(
        inspect(&truncated, 77, Layout::Unified),
        Err(Error::Truncated)
    );

    let mut length_overflow = valid.clone();
    length_overflow.extend_from_slice(&19u32.to_le_bytes());
    length_overflow.extend_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        inspect(&length_overflow, 77, Layout::Unified),
        Err(Error::Truncated)
    );

    let mut address_overflow = valid.clone();
    append_section(&mut address_overflow, 20, u32::MAX, &[6, 0, 0, 0]);
    assert_eq!(
        inspect(&address_overflow, 77, Layout::Unified),
        Err(Error::Section)
    );

    let mut too_many = valid;
    for _ in 0..1024 {
        append_tlv(&mut too_many, 0x10_0000, &[]);
    }
    assert_eq!(
        inspect(&too_many, 77, Layout::Unified),
        Err(Error::TooLarge)
    );
}

#[test]
fn requires_cpu_order_paging_size_and_the_profile_init_layout() {
    assert_eq!(
        inspect(&image(77, Layout::Unified), 77, Layout::SeparateInit),
        Err(Error::Layout)
    );
    assert_eq!(
        inspect(&image(46, Layout::SeparateInit), 46, Layout::Unified),
        Err(Error::Layout)
    );

    let mut wrong_paging_size = header(77);
    metadata(&mut wrong_paging_size, 77, 8192);
    append_runtime(&mut wrong_paging_size, 4096);
    assert_eq!(
        inspect(&wrong_paging_size, 77, Layout::Unified),
        Err(Error::Layout)
    );

    let mut backwards = header(77);
    metadata(&mut backwards, 77, 4096);
    append_section(&mut backwards, 19, PAGING_SEPARATOR, &[0; 4]);
    append_runtime(&mut backwards, 4096);
    assert_eq!(inspect(&backwards, 77, Layout::Unified), Err(Error::Layout));
}

#[test]
fn confines_cnvi_candidates_to_known_subsystem_ids() {
    let qu = profiles::lookup(0x8086, 0xa0f0, 0x8086, 0x0074).unwrap();
    let names: Vec<&str> = qu.firmware.iter().map(|item| item.path).collect();
    assert!(names
        .iter()
        .any(|name| name.ends_with("iwlwifi-Qu-b0-hr-b0-77.ucode")));
    assert!(names
        .iter()
        .any(|name| name.ends_with("iwlwifi-Qu-c0-hr-b0-77.ucode")));
    assert!(names
        .iter()
        .any(|name| name.ends_with("iwlwifi-QuZ-a0-hr-b0-77.ucode")));
    assert_eq!(names.len(), 3);
    let gf = profiles::lookup(0x8086, 0x51f0, 0x8086, 0x0094).unwrap();
    assert_eq!(gf.firmware.len(), 1);
    assert!(matches!(gf.csr.unwrap().match_firmware(0x430, None), Err(profiles::MatchError::MissingRfId)));
    assert!(profiles::lookup(0x8086, 0x51f0, 0x1462, 0x0074)
        .unwrap()
        .firmware
        .is_empty());
    let gf = profiles::lookup(0x8086, 0x51f1, 0x8086, 0x0094).unwrap();
    assert_eq!(gf.firmware.len(), 1);
    assert!(matches!(gf.csr.unwrap().match_firmware(0x430, None), Err(profiles::MatchError::MissingRfId)));
    assert_eq!(
        profiles::lookup(0x14c3, 0x0608, 0x105b, 0xe0c7)
            .unwrap()
            .name,
        "MediaTek MT7921"
    );
    assert!(profiles::lookup(0x8086, 0x100e, 0, 0).is_none());
}

#[test]
fn exact_non_intel_pci_inventory_never_selects_firmware_or_gen2() {
    use drivers::pci::fixture_device;
    for (vendor, ids, name) in [
        (0x10ec, &[0xb723][..], "Realtek RTL8723BE"),
        (0x10ec, &[0xb821,0xc821][..], "Realtek RTL8821CE"),
        (0x10ec, &[0xb822][..], "Realtek RTL8822BE"),
        (0x10ec, &[0xc822,0xc82f][..], "Realtek RTL8822CE"),
        (0x10ec, &[0x8852,0xa85a][..], "Realtek RTL8852AE"),
        (0x10ec, &[0xb852,0xb85b][..], "Realtek RTL8852BE"),
        (0x10ec, &[0xc852][..], "Realtek RTL8852CE"),
        (0x168c, &[0x0030][..], "Qualcomm Atheros AR9300"),
        (0x168c, &[0x0032][..], "Qualcomm Atheros AR9485"),
        (0x168c, &[0x0033][..], "Qualcomm Atheros AR9580"),
        (0x168c, &[0x0034][..], "Qualcomm Atheros AR9462"),
        (0x168c, &[0x003c][..], "Qualcomm Atheros QCA988X"),
        (0x0777, &[0x11ac][..], "Qualcomm Atheros QCA988X"),
        (0x168c, &[0x0040][..], "Qualcomm Atheros QCA99X0"),
        (0x168c, &[0x0046][..], "Qualcomm Atheros QCA9984"),
        (0x168c, &[0x0050][..], "Qualcomm Atheros QCA9887"),
        (0x168c, &[0x0056][..], "Qualcomm Atheros QCA9888"),
        (0x168c, &[0x003e][..], "Qualcomm Atheros QCA6174"),
        (0x168c, &[0x0041][..], "Qualcomm Atheros QCA6164"),
        (0x168c, &[0x0042][..], "Qualcomm Atheros QCA9377 candidate"),
        (0x17cb, &[0x1101][..], "Qualcomm QCA6390"),
        (0x17cb, &[0x1103][..], "Qualcomm WCN6855"),
        (0x17cb, &[0x1104][..], "Qualcomm QCN9074"),
        (0x17cb, &[0x1107][..], "Qualcomm WCN7850"),
        (0x17cb, &[0x1109][..], "Qualcomm QCN9274"),
        (0x14c3, &[0x0608,0x7961][..], "MediaTek MT7921"),
        (0x14c3, &[0x0616,0x7922][..], "MediaTek MT7922"),
        (0x0b48, &[0x7922][..], "MediaTek MT7922"),
        (0x14c3, &[0x7920][..], "MediaTek MT7920"),
        (0x14c3, &[0x0717,0x7925][..], "MediaTek MT7925"),
    ] {
        for &id in ids {
            let profile=profiles::lookup(vendor,id,0x1462,1).unwrap();
            assert_eq!(profile.name,name);
            assert!(profile.firmware.is_empty());
            assert!(profile.csr.is_none());
            assert!(wifi::gen2_target(fixture_device(0x10,vendor,id,0x80)).is_none());
        }
        assert!(profiles::lookup(vendor,0xffff,0,0).is_none());
    }
    assert!(profiles::lookup(0x10ec,0x1103,0,0).is_none());
    assert!(profiles::lookup(0x0b48,0x7925,0,0).is_none());
}

#[test]
fn intel_csr_requires_memory_decode_d0_and_a_valid_bar() {
    use drivers::pci::fixture_device;
    use intel_csr::ProbeError;

    for (device, expected) in [
        (0x1a, ProbeError::MemoryDecodingDisabled),
        (0x1b, ProbeError::PciConfigUnavailable),
        (0x15, ProbeError::PowerStateNotD0(3)),
        (0x1c, ProbeError::PowerStateUnknown),
        (0x1d, ProbeError::InvalidBar0),
        (0x1e, ProbeError::InvalidRevision),
        (0x1f, ProbeError::MapBar0),
    ] {
        let device = fixture_device(device, 0x8086, 0xa0f0, 0x80);
        assert_eq!(intel_csr::probe(device, true), Err(expected));
        memory::vmm::assert_unmapped();
    }

    let ax201 = fixture_device(0x18, 0x8086, 0xa0f0, 0x80);
    let revision_only = intel_csr::probe(ax201, false).unwrap();
    assert_eq!(revision_only.hw_revision, 0x332);
    assert_eq!(revision_only.rf_id, None);
    let with_rf_id = intel_csr::probe(ax201, true).unwrap();
    assert_eq!(with_rf_id.rf_id, Some(0x10_a100));
    memory::vmm::assert_unmapped();
}

#[test]
fn matches_ax201_with_known_csr_revision_and_hr2_radio() {
    use profiles::MatchError;

    let qu = profiles::lookup(0x8086, 0xa0f0, 0x8086, 0x0074)
        .unwrap()
        .csr
        .unwrap();
    assert!(qu.reads_rf_id());
    assert!(!profiles::lookup(0x8086, 0x2723, 0x8086, 0x0084)
        .unwrap()
        .csr
        .unwrap()
        .reads_rf_id());
    let hr2 = Some(0x10_a100);
    for (revision, expected) in [
        (0x331, "iwlwifi-Qu-b0-hr-b0-77.ucode"),
        (0x332, "iwlwifi-Qu-c0-hr-b0-77.ucode"),
        (0x351, "iwlwifi-QuZ-a0-hr-b0-77.ucode"),
    ] {
        let spec = qu.match_firmware(revision, hr2).unwrap().unwrap();
        assert!(spec.path.ends_with(expected));
    }
    assert!(matches!(
        qu.match_firmware(0x331, None),
        Err(MatchError::MissingRfId)
    ));
    for rf_id in [0x10_5100, 0x10_10_a100] {
        assert!(matches!(
            qu.match_firmware(0x331, Some(rf_id)),
            Err(MatchError::UnexpectedRfId)
        ));
    }
    assert!(matches!(
        qu.match_firmware(0x370, hr2),
        Err(MatchError::UnsupportedRevision)
    ));
}

#[test]
fn matches_gen2_boot_target_and_reads_one_archive_candidate() {
    use drivers::pci::fixture_device;
    use wifi::ArchiveError;

    let qu = fixture_device(0x18, 0x8086, 0xa0f0, 0x80);
    let target = wifi::gen2_target(qu).unwrap();
    assert!(target.integrated());
    assert!(wifi::gen2_in_d0(qu));
    assert!(!wifi::gen2_in_d0(fixture_device(
        0x15, 0x8086, 0x51f1, 0x80
    )));
    let read_qu = |offset| match offset {
        0x28 => 0x332,
        0x9c => 0x10_a100,
        _ => panic!("unexpected CSR offset {offset:x}"),
    };
    let (revision, path) = target.resolve(read_qu).unwrap();
    assert_eq!(revision, 0x332);
    assert!(path.ends_with("iwlwifi-Qu-c0-hr-b0-77.ucode"));
    assert!(target
        .resolve(|offset| if offset == 0x9c { 0 } else { read_qu(offset) })
        .is_none());

    let ax200 = wifi::gen2_target(fixture_device(0x1a, 0x8086, 0x2723, 0x80)).unwrap();
    assert!(!ax200.integrated());
    let (_, cc_path) = ax200
        .resolve(|offset| {
            assert_eq!(offset, 0x28);
            0x340
        })
        .unwrap();
    assert!(cc_path.ends_with("iwlwifi-cc-a0-77.ucode"));
    assert!(ax200.resolve(|_| 0x370).is_none());
    for (device, vendor, id, subclass) in [
        (0x0f, 0x8086, 0x2725, 0x80),
        (0x14, 0x8086, 0x51f0, 0x80),
        (0x15, 0x8086, 0x51f1, 0x80),
        (0x16, 0x14c3, 0x0608, 0x80),
        (0x17, 0x8086, 0x100e, 0x00),
    ] {
        assert!(wifi::gen2_target(fixture_device(device, vendor, id, subclass)).is_none());
    }

    let mut bytes = image(77, Layout::Unified);
    append_tlv(&mut bytes, 23, &0x0033_0018u32.to_le_bytes());
    append_tlv(&mut bytes, 48, &[1, 0, 99, 6]);
    let bytes: &'static [u8] = Box::leak(bytes.into_boxed_slice());
    let mut archive = initrd::Initrd(vec![initrd::File {
        name: path.into(),
        data: bytes,
    }]);
    assert!(target.has_archive_candidate(&archive));
    assert!(!ax200.has_archive_candidate(&archive));
    assert!(matches!(
        wifi::firmware_bytes(&archive, cc_path),
        Err(ArchiveError::Missing)
    ));
    let found = wifi::firmware_bytes(&archive, path).unwrap();
    let sections = wifi::firmware::gen2_sections(found, 77).unwrap();
    assert_eq!(sections.phy_config(), 0x0033_0018);
    assert!(!sections.nvm_v4());
    assert!(!sections.lar_supported());
    assert!(!sections.supports_passive_scan());
    let sections: Vec<_> = sections.collect();
    assert_eq!(sections.len(), 4);
    assert_eq!(sections[0].image, wifi::firmware::Gen2Image::Lmac);
    assert_eq!(sections[3].data.len(), 4096);
    archive.0.push(initrd::File {
        name: path.into(),
        data: bytes,
    });
    assert!(matches!(
        wifi::firmware_bytes(&archive, path),
        Err(ArchiveError::Duplicate)
    ));
}

#[test]
fn boot_reads_the_matched_archive_entry_and_reports_an_inactive_transport() {
    let mut files = Vec::new();
    for (device, suffix) in [
        (0x51f0, "so-a0-hr-b0-89.ucode"),
        (0xa0f0, "Qu-c0-hr-b0-77.ucode"),
    ] {
        let profile = profiles::lookup(0x8086, device, 0x8086, 0x0074).unwrap();
        let spec = profile
            .firmware
            .iter()
            .find(|spec| spec.path.ends_with(suffix))
            .unwrap();
        files.push(initrd::File {
            name: spec.path.into(),
            data: Box::leak(image(spec.api, spec.layout).into_boxed_slice()),
        });
    }
    // Actual Gen3 inventory exercises the existing read-only probe and
    // immutable boot-archive parser. No write operation exists in this fixture.
    let profile = profiles::lookup(0x8086,0x2725,0x8086,0x0020).unwrap();
    let spec = &profile.firmware[0];
    let mut ty = image(89, Layout::Unified);
    append_tlv(&mut ty,52,&[1;32]);
    files.push(initrd::File { name:spec.path.into(), data:Box::leak(ty.into_boxed_slice()) });
    let (pnvm,_) = spec.pnvm_companion().unwrap();
    files.push(initrd::File { name:pnvm.into(), data:Box::leak(pnvm_block(1,0x42).into_boxed_slice()) });
    // MediaTek is an independent container inspection; the PCI fixture
    // refuses any register access to non-Intel devices.
    let mut patch=vec![0u8;96+64+4];
    patch[44..48].copy_from_slice(&1u32.to_be_bytes());
    patch[96..100].copy_from_slice(&2u32.to_be_bytes());
    patch[100..104].copy_from_slice(&160u32.to_be_bytes());
    patch[104..108].copy_from_slice(&4u32.to_be_bytes());
    patch[108..112].copy_from_slice(&0x1000u32.to_be_bytes());
    patch[112..116].copy_from_slice(&4u32.to_be_bytes());
    let mut wm=vec![0u8;4+40+36];
    wm[20..24].copy_from_slice(&0x1000u32.to_le_bytes());
    wm[24..28].copy_from_slice(&4u32.to_le_bytes());
    wm[46]=1;
    let patch: &'static [u8]=Box::leak(patch.into_boxed_slice());
    let wm: &'static [u8]=Box::leak(wm.into_boxed_slice());
    files.push(initrd::File{name:wifi::mt7921_firmware::PATCH_PATH.into(),data:patch});
    files.push(initrd::File{name:wifi::mt7921_firmware::WM_PATH.into(),data:wm});
    files.push(initrd::File{name:wifi::mt7921_firmware::WM_PATH.into(),data:wm});
    let mut mfw=vec![0u8;16+2*16+8];
    mfw[0]=0xff; mfw[1]=2; mfw[4..8].copy_from_slice(&[0,29,29,8]);
    for (i,cut) in [1u8,2].into_iter().enumerate() {
        let start=16+i*16;
        mfw[start]=cut; mfw[start+1]=5;
        mfw[start+4..start+8].copy_from_slice(&(48u32+i as u32*4).to_le_bytes());
        mfw[start+8..start+12].copy_from_slice(&4u32.to_le_bytes());
    }
    files.push(initrd::File {
        name:"/system/firmware/realtek/rtw89/rtw8852b_fw-1.bin".into(),
        data:Box::leak(mfw.into_boxed_slice()),
    });
    // Actual runtime adapter classification: a proper board envelope, a
    // malformed candidate, and duplicate archive entries never select a board.
    let mut group = Vec::new();
    append_tlv(&mut group, 0, b"bus=pci");
    append_tlv(&mut group, 1, &[1, 2, 3]);
    let mut board = b"QCA-ATH11K-BOARD\0mmm".to_vec();
    append_tlv(&mut board, 0, &group);
    files.push(initrd::File { name: "/system/firmware/qualcomm/ath11k/WCN6855/hw2.0/board-2.bin".into(), data: Box::leak(board.into_boxed_slice()) });
    files.push(initrd::File { name: "/system/firmware/qualcomm/ath11k/QCA6698AQ/hw2.1/board-2.bin".into(), data: b"invalid" });
    for data in [b"a".as_slice(), b"b".as_slice()] {
        files.push(initrd::File { name: "/system/firmware/qualcomm/ath11k/WCN6855/hw2.0/m3.bin".into(), data });
    }
    assert!(initrd::ARCHIVE.set(initrd::Initrd(files)).is_ok());
    wifi::init();
    memory::vmm::assert_unmapped();
    let log = serial::LOG.lock().unwrap();
    assert!(log.contains(
        "8086:51f0 subsystem=8086:0074 revision=01 profile=Intel AX201 So transport=unavailable"
    ));
    assert!(log.contains("iwlwifi-so-a0-hr-b0-89.ucode layout=valid api=89"));
    assert!(log.contains(
        "8086:51f1 subsystem=8086:0094 revision=01 profile=Intel AX211 So GF candidate transport=unavailable"
    ));
    assert!(log.contains("Intel CSR unavailable reason=PowerStateNotD0(3)"));
    assert!(log.contains("Intel CSR hw-rev=00000370 hw-rf-id=0010a100"));
    assert!(log.contains("Intel CSR hw-rev=00000332 hw-rf-id=0010a100"));
    assert!(log.contains("Intel CSR hw-rev=00000351 hw-rf-id=unavailable"));
    assert!(log.contains("firmware match unresolved reason=MissingRfId"));
    assert!(log.contains("iwlwifi-Qu-c0-hr-b0-77.ucode layout=valid api=77"));
    for (id, name) in [
        ("10ec:b852", "Realtek RTL8852BE"),
        ("168c:0042", "Qualcomm Atheros QCA9377 candidate"),
        ("17cb:1103", "Qualcomm WCN6855"),
        ("14c3:7925", "MediaTek MT7925"),
    ] {
        assert!(log.contains(&format!("{id} subsystem=1462:0001 revision=01 profile={name} transport=unavailable")));
    }
    assert!(log.contains("Qualcomm WCN6855 family=ath11k BAR=0 stream-dma-bits=36 coherent-dma-bits=32 stepping=unresolved board=unresolved selection=unresolved transport=unavailable mmio=false dma=false"));
    assert!(log.contains("Qualcomm candidate /system/firmware/qualcomm/ath11k/WCN6855/hw2.0/amss.bin container=missing"));
    assert!(log.contains("Qualcomm candidate /system/firmware/qualcomm/ath11k/QCA2066/hw2.1/board-2.bin container=missing"));
    assert!(log.contains("Qualcomm candidate /system/firmware/qualcomm/ath11k/WCN6855/hw2.0/board-2.bin container=bounded"));
    assert!(log.contains("Qualcomm candidate /system/firmware/qualcomm/ath11k/WCN6855/hw2.0/m3.bin container=duplicate"));
    assert!(log.contains("Qualcomm candidate /system/firmware/qualcomm/ath11k/QCA6698AQ/hw2.1/board-2.bin container=invalid"));

    assert!(log.contains("Qualcomm candidate /system/firmware/qualcomm/ath10k/QCA9377/hw1.0/firmware-6.bin container=missing"));
    assert!(log.contains("rtw8852b_fw-1.bin catalogue=bounded version=0.29.29.8 suits=2 CE=2 normal=0 possible-cuts=15 selection=unresolved"));
    assert!(log.contains("RTL8852BE PCI 10ec:b852 class=0280 header=80 D0 BAR2=f10a0000 wide=false extent=unknown owner=unresolved mapped=false transport=unavailable"));
    assert!(log.contains("14c3:0608"));
    assert!(log.contains("14c3:0616 subsystem=1462:0001 revision=01 profile=MediaTek MT7922 transport=unavailable"));
    assert!(log.contains("WIFI_MT7922_patch_mcu_1_1_hdr.bin container=missing"));
    assert!(log.contains("WIFI_RAM_CODE_MT7922_1.bin container=missing"));
    assert!(log.contains("WIFI_MT7961_patch_mcu_1_2_hdr.bin container=bounded regions=1 download-bytes=4"));
    assert!(log.contains("WIFI_RAM_CODE_MT7961_1.bin container=duplicate"));
    assert!(!log.contains("MT7921 WM /system/firmware/mediatek/WIFI_RAM_CODE_MT7961_1.bin container=bounded"));
    assert!(!log.contains("8086:100e"));
    assert!(log.contains("8086:2725 subsystem=8086:0020 revision=01 profile=Intel AX210 Ty GF candidate transport=unavailable"));
    assert!(log.contains("Intel Gen3 IML candidate bytes=32 transport=unavailable"));
    assert!(log.contains("Intel Gen3 IML missing transport=unavailable"));
    assert!(log.contains("iwlwifi-ty-a0-gf-a0.pnvm catalogue=bounded blocks=1 sections=2 bytes=8 selection=unresolved transport=unavailable"));
    assert_eq!(log.matches("firmware matched=").count(), 3);
    assert_eq!(log.matches("firmware candidate=").count(), 4);
}

#[test]
#[ignore = "requires an installed linux-firmware Intel directory"]
fn validates_installed_ucode() {
    let directory = PathBuf::from(std::env::var_os("DUNIT_TEST_WIFI_FIRMWARE_DIR").unwrap());
    let mut seen = BTreeSet::new();
    let mut gen2_contexts = 0;
    for (device, subdevice) in [
        (0x9df0, 0x0034),
        (0x2723, 0x0084),
        (0xa0f0, 0x0074),
        (0x51f0, 0x0074),
    ] {
        let profile = profiles::lookup(0x8086, device, 0x8086, subdevice).unwrap();
        for spec in profile.firmware {
            if !seen.insert(spec.path) {
                continue;
            }
            let filename = spec.path.rsplit('/').next().unwrap();
            let path = directory.join(filename);
            let bytes = if path.is_file() {
                fs::read(path).unwrap()
            } else {
                let packed = directory.join(format!("{filename}.zst"));
                let file = fs::File::open(&packed)
                    .unwrap_or_else(|error| panic!("{}: {error}", packed.display()));
                let output = Command::new("zstd")
                    .arg("-dc")
                    .stdin(file)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "missing or invalid {}",
                    packed.display()
                );
                output.stdout
            };
            let info = inspect(&bytes, spec.api, spec.layout)
                .unwrap_or_else(|error| panic!("{filename}: {error:?}"));
            println!("{filename} {info:?}");
            if info.api == 77 {
                check_gen2_context(filename, &bytes, &info);
                gen2_contexts += 1;
            }
        }
    }
    assert_eq!(seen.len(), 6);
    assert_eq!(gen2_contexts, 4);
}

fn check_gen2_context(filename: &str, bytes: &[u8], info: &firmware::FirmwareInfo) {
    let sections = firmware::gen2_sections(bytes, info.api).unwrap();
    assert_eq!(sections.phy_config(), 0x0033_0018);
    assert!(sections.nvm_v4());
    assert!(sections.lar_supported());
    assert!(sections.supports_passive_scan(), "{filename}");
    println!("{filename} station version witnesses={:?} phy-layout-only={:?}",sections.station_versions().collect::<Vec<_>>(),sections.phy_layout_witness());
    let mut map = gen2_context::DramMap::new();
    let mut address = 0x10_0000;
    let mut counts = [0; 3];
    for section in sections {
        map.push(section.image, address, section.data.len())
            .unwrap();
        address += (section.data.len() as u64).next_multiple_of(4096);
        counts[section.image as usize] += 1;
    }
    assert_eq!(counts[0] + counts[1], info.runtime_sections);
    let queues = gen2_context::Queues {
        free_rbd: 0x20_000,
        used_rbd: 0x21_000,
        rbd_status: 0x21_800,
        command: 0x22_000,
    };
    let mut context = [0; gen2_context::CONTEXT_BYTES];
    gen2_context::write(&mut context, 0x340, queues, &map).unwrap();
    println!(
        "{filename} Gen2 context bytes={} LMAC/UMAC/paging={counts:?} scan=v15",
        context.len()
    );
}

#[test]
fn gen2_nvm_capabilities_follow_their_tlv_word_indexes() {
    let mut bytes = image(77, Layout::Unified);
    append_tlv(&mut bytes, 23, &0x0033_0018u32.to_le_bytes());
    append_tlv(&mut bytes, 48, &[1, 0, 99, 6]);
    append_tlv(&mut bytes, 29, &[0, 0, 0, 0, 0, 0, 1, 0]);
    append_tlv(&mut bytes, 30, &[1, 0, 0, 0, 2, 0, 0, 0]);
    let sections = firmware::gen2_sections(&bytes, 77).unwrap();
    assert!(!sections.nvm_v4());
    assert!(!sections.lar_supported());

    append_tlv(&mut bytes, 29, &[1, 0, 0, 0, 0, 0, 1, 0]);
    append_tlv(&mut bytes, 30, &[0, 0, 0, 0, 2, 0, 0, 0]);
    let sections = firmware::gen2_sections(&bytes, 77).unwrap();
    assert!(sections.nvm_v4());
    assert!(sections.lar_supported());

    append_tlv(&mut bytes, 29, &[0; 4]);
    assert_eq!(
        firmware::gen2_sections(&bytes, 77).err(),
        Some(Error::Metadata)
    );
}

#[test]
fn gen2_station_versions_are_read_only_exact_group_witnesses() {
    use firmware::VersionWitness::{Missing,Version,Unknown,Duplicate};
    let mut bytes=image(77,Layout::Unified);
    append_tlv(&mut bytes,23,&0x0033_0018u32.to_le_bytes());
    append_tlv(&mut bytes,48,&[1,0,99,6]);
    let empty=firmware::gen2_sections(&bytes,77).unwrap();
    assert!(empty.station_versions().all(|(_,v)|v==Missing));
    // Legacy command lookup is group 1; notifications keep exact group 0.
    append_tlv(&mut bytes,48,&[0x08,0,10,11,0x08,1,0,99,0x28,1,99,3,
        0x1c,0,99,8,0x1c,1,7,9,0x2a,0,4,0,0x17,5,3,99]);
    let mut sections=firmware::gen2_sections(&bytes,77).unwrap();
    let witnesses=sections.station_versions().collect::<Vec<_>>();
    assert_eq!(witnesses,[
        ("PHY_CONTEXT",Version(0)),("MAC_CONTEXT",Unknown),("BINDING_CONTEXT",Missing),
        ("ADD_STA",Missing),("REMOVE_STA",Missing),("TIME_EVENT",Missing),
        ("TIME_EVENT_NOTIF",Version(0)),("TX_CMD",Version(7)),("TX_NOTIF",Version(8)),
        ("SCD_QUEUE_CFG",Missing),("SCD_QUEUE_CONFIG",Version(3)),("RLC_CONFIG",Missing),
    ]);
    // Metadata is not recovered from a consumed mutable TLV iterator.
    while sections.next().is_some(){}
    assert_eq!(sections.station_versions().collect::<Vec<_>>(),witnesses);
    append_tlv(&mut bytes,48,&[0x08,1,0,99,0x1c,0,7,8,0x28,1,6,0]);
    let sections=firmware::gen2_sections(&bytes,77).unwrap();
    let values=sections.station_versions().collect::<Vec<_>>();
    for (name,value) in values {
        if matches!(name,"PHY_CONTEXT"|"TX_NOTIF"|"MAC_CONTEXT"){assert_eq!(value,Duplicate);}
    }
    assert!(!sections.supports_passive_scan());
}

#[test]
#[ignore = "requires exact linux-firmware 20250613 MT7921 pair"]
fn validates_mt7921_firmware_20250613() {
    use wifi::mt7921_firmware::{inspect_patch,inspect_wm,PatchInfo,WmInfo};
    let directory=PathBuf::from(std::env::var_os("DUNIT_TEST_MT7921_FIRMWARE_DIR").unwrap());
    let patch=fs::read(directory.join("WIFI_MT7961_patch_mcu_1_2_hdr.bin")).unwrap();
    let wm=fs::read(directory.join("WIFI_RAM_CODE_MT7961_1.bin")).unwrap();
    assert_eq!(patch.len(),92192);
    assert_eq!(wm.len(),791652);
    assert_eq!(inspect_patch(&patch),Ok(PatchInfo{regions:1,download_bytes:92032,hw_sw_version:0x8a108a10}));
    assert_eq!(inspect_wm(&wm),Ok(WmInfo{regions:5,downloadable:4,
        download_bytes:702848,unparsed_tail_bytes:152,chip_id:13,format_version:2}));

    // Compare every queued byte to the independently pinned source ranges.
    use wifi::mt7921_firmware::transfer::Plan;
    fn check(plan:&Plan<'_>, image:&[u8], want:&[(u8,u32,usize,usize,usize)]) {
        assert_eq!(plan.regions().len(), want.len());
        for (r, &(cmd,addr,start,len,chunks)) in plan.regions().iter().zip(want) {
            let pending=r.begin(3).unwrap().try_queue(|req| {
            assert_eq!((req.command,req.sequence),(cmd,3));
            assert_eq!(&req.body[..4],&addr.to_le_bytes());
            assert_eq!(&req.body[4..8],&(len as u32).to_le_bytes());
            assert_eq!(&req.body[8..],&0x80000000u32.to_le_bytes());
                Ok::<_,()>(())
            }).ok().unwrap();
            let pending=pending.on_init_response(4).err().unwrap();
            let mut cursor=pending.on_init_response(3).ok().unwrap();
            let mut offset=0;
            let mut admitted=0;
            while offset<len {
                let n=(len-offset).min(4096);
                let expected=&image[start+offset..start+offset+n];
                assert_eq!(cursor.try_queue(|buf| {assert_eq!(buf,expected);Err(7)}),Err(7));
                assert_eq!(cursor.try_queue(|buf| {assert_eq!(buf,expected);Ok::<_,()>(())}),Ok(true));
                offset+=n;admitted+=1;
            }
            assert_eq!((offset,admitted),(len,chunks));
            assert_eq!(cursor.try_queue(|_| panic!("spurious empty chunk")),Ok::<_,()>(false));
        }
    }
    let p=Plan::patch(&patch).unwrap();
    assert_eq!(p.wm_override,None);
    assert_eq!(p.summary(),(23,1,0));
    check(&p,&patch,&[(5,0x900000,160,92032,23)]);
    let w=Plan::wm(&wm).unwrap();
    assert_eq!(w.wm_override.unwrap().get(),0x915000);
    assert_eq!(w.summary(),(173,0,0));
    check(&w,&wm,&[(1,0x915000,0,363536,89),(1,0x02015c00,363536,272400,67),
                   (1,0x404400,635936,15376,4),(1,0xe0270000,651312,51536,13)]);
    wifi::mt7921_firmware::tx::tests::exact_pair(&patch,&wm);
    wifi::mt7921_firmware::boot::tests::exact_pair(&patch,&wm);
}

fn pnvm_block(id:u32, mac:u16)->Vec<u8> {
    let mut bytes=Vec::new();
    append_tlv(&mut bytes,64,&[id.to_le_bytes(),[0;4],[0;4]].concat());
    let mut hw=[0u8;12];hw[..2].copy_from_slice(&mac.to_le_bytes());hw[2..4].copy_from_slice(&0x10du16.to_le_bytes());
    append_tlv(&mut bytes,58,&hw);
    append_tlv(&mut bytes,62,&1u32.to_le_bytes());
    append_section(&mut bytes,19,0xcafedead,&[0;4]);
    append_section(&mut bytes,19,0xdeadcafe,&[0;4]);
    bytes
}

#[test]
fn exact_gen3_candidate_match_requires_mac_radio_and_no_cdb() {
    use profiles::MatchError;
    for (device,subdevice,revisions,name) in [
        (0x2725,0x0020,&[0x420][..],"iwlwifi-ty-a0-gf-a0-89.ucode"),
        (0x2725,0x0090,&[0x370,0x431][..],"iwlwifi-so-a0-gf-a0-89.ucode"),
        (0x51f1,0x0094,&[0x370,0x431][..],"iwlwifi-so-a0-gf-a0-89.ucode"),
        (0x7a70,0x0090,&[0x370,0x431][..],"iwlwifi-so-a0-gf-a0-89.ucode"),
    ] {
        let p=profiles::lookup(0x8086,device,0x8086,subdevice).unwrap();
        let csr=p.csr.unwrap();
        for &rev in revisions {
            let spec=csr.match_firmware(rev,Some(0x10d000)).unwrap().unwrap();
            assert!(spec.path.ends_with(name));assert_eq!(spec.api,89);
            for rf in [0x10a000,0x10e000,0x1010d000] {
                assert!(matches!(csr.match_firmware(rev,Some(rf)),Err(MatchError::UnexpectedRfId)));
            }
            assert!(matches!(csr.match_firmware(rev,None),Err(MatchError::MissingRfId)));
        }
        assert!(matches!(csr.match_firmware(0x440,Some(0x10d000)),Err(MatchError::UnsupportedRevision)));
    }
    for (device,subdevice) in [(0x2725,0xffff),(0x51f1,0x00b0),(0x54f0,0x0274)] {
        assert!(profiles::lookup(0x8086,device,0x8086,subdevice).unwrap().firmware.is_empty());
    }
}

#[test]
fn gen3_iml_and_pnvm_catalogue_is_bounded_and_fail_closed() {
    let mut fw=image(89,Layout::Unified);
    assert_eq!(inspect(&fw,89,Layout::Unified).unwrap().iml_bytes,None);
    append_tlv(&mut fw,52,&[5;32]);
    assert_eq!(inspect(&fw,89,Layout::Unified).unwrap().iml_bytes,Some(32));
    append_tlv(&mut fw,52,&[1;4]);
    assert_eq!(inspect(&fw,89,Layout::Unified),Err(Error::Metadata));
    let mut fw=image(89,Layout::Unified);append_tlv(&mut fw,52,&[]);
    assert_eq!(inspect(&fw,89,Layout::Unified),Err(Error::Metadata));
    let mut pnvm=pnvm_block(1,0x42);
    assert_eq!(firmware::inspect_gf_pnvm(&pnvm,true).unwrap(),firmware::PnvmInfo{blocks:1,sections:2,payload_bytes:8});
    assert!(firmware::inspect_gf_pnvm(&pnvm,false).is_err());
    for cut in 0..pnvm.len(){assert!(firmware::inspect_gf_pnvm(&pnvm[..cut],true).is_err());}
    let mut dup=pnvm.clone();dup.extend_from_slice(&pnvm);assert!(firmware::inspect_gf_pnvm(&dup,true).is_err());
    pnvm.extend_from_slice(&pnvm_block(2,0x42));
    assert_eq!(firmware::inspect_gf_pnvm(&pnvm,true).unwrap().blocks,2);
    append_tlv(&mut pnvm,100,&[0;4]);assert!(firmware::inspect_gf_pnvm(&pnvm,true).is_err());
}

#[test]
#[ignore="requires exact official API89 UCODE and PNVM files"]
fn official_gen3_iml_and_pnvm_catalogues() {
    let dir=PathBuf::from(std::env::var_os("DUNIT_TEST_GEN3_FIRMWARE_DIR").unwrap());
    for (name,size) in [("iwlwifi-so-a0-hr-b0-89.ucode",1_526_824),("iwlwifi-so-a0-gf-a0-89.ucode",1_736_028),("iwlwifi-ty-a0-gf-a0-89.ucode",1_677_896)] {
        let bytes=fs::read(dir.join(name)).unwrap();assert_eq!(bytes.len(),size);
        let info=inspect(&bytes,89,Layout::Unified).unwrap();assert_eq!(info.iml_bytes,Some(13_944));
        println!("{name} {info:?}");
    }
    for (name,size,ty,payload) in [("iwlwifi-so-a0-gf-a0.pnvm",55_208,false,54_824usize),("iwlwifi-ty-a0-gf-a0.pnvm",55_052,true,54_748usize)] {
        let bytes=fs::read(dir.join(name)).unwrap();assert_eq!(bytes.len(),size);
        let info=firmware::inspect_gf_pnvm(&bytes,ty).unwrap();assert_eq!((info.blocks,info.sections,info.payload_bytes),(4,8,payload));
        assert!(firmware::inspect_gf_pnvm(&bytes,!ty).is_err());
        println!("{name} {info:?}");
    }
}

#[test]
#[ignore="requires exact linux-firmware 20250613 MT7922 pair"]
fn validates_mt7922_firmware_20250613(){
    use wifi::mt7921_firmware::{Chip,inspect_patch,inspect_wm,PatchInfo,WmInfo,transfer::Plan};
    let dir=PathBuf::from(std::env::var_os("DUNIT_TEST_MT7922_FIRMWARE_DIR").unwrap());let pins=Chip::Mt7922.pair();
    let patch=fs::read(dir.join(pins.patch.path.rsplit('/').next().unwrap())).unwrap();let wm=fs::read(dir.join(pins.wm.path.rsplit('/').next().unwrap())).unwrap();
    assert_eq!((patch.len(),wm.len()),(pins.patch.bytes,pins.wm.bytes));
    assert_eq!(inspect_patch(&patch),Ok(PatchInfo{regions:1,download_bytes:137472,hw_sw_version:0x8a108a10}));
    assert_eq!(inspect_wm(&wm),Ok(WmInfo{regions:6,downloadable:5,download_bytes:771024,unparsed_tail_bytes:144,chip_id:16,format_version:2}));
    let p=Plan::patch(&patch).unwrap();let w=Plan::wm(&wm).unwrap();assert_eq!(p.summary(),(34,1,1));assert_eq!(w.summary(),(190,0,5));assert_eq!(w.wm_override.unwrap().get(),0x91b000);
    for (plan,image,want) in [(&p,&patch[..],&[(0x900000u32,160usize,137472usize)][..]),(&w,&wm[..],&[(0x91b000,0,341904),(0x02015c00,341904,288720),(0x404400,630624,15312),(0x0210a000,645936,8144),(0xe0200000,654080,116944)][..])]{
        assert_eq!(plan.regions().len(),want.len());for(r,&(addr,start,len))in plan.regions().iter().zip(want){let pending=r.begin(4).unwrap().try_queue(|q|{assert_eq!(q.sequence,4);assert_eq!(&q.body[..4],&addr.to_le_bytes());assert_eq!(&q.body[4..8],&(len as u32).to_le_bytes());assert_eq!(&q.body[8..],&0x80000009u32.to_le_bytes());Ok::<_,()>(())}).ok().unwrap();let mut cursor=pending.on_init_response(4).ok().unwrap();let mut off=0;while off<len{let n=(len-off).min(4096);assert_eq!(cursor.try_queue(|b|{assert_eq!(b,&image[start+off..start+off+n]);Ok::<_,()>(())}),Ok(true));off+=n;}assert_eq!(cursor.try_queue(|_|panic!("empty packet")),Ok::<_,()>(false));}
    }
    wifi::mt7921_firmware::boot::tests::exact_7922_pair(&patch,&wm);
}

#[test]
fn wifi_report_family_uses_exact_existing_inventory_without_transport_inference() {
    assert_eq!(wifi::report_family(0x10ec,0xb852,0x1462,0x0001),"Realtek RTL8852BE");
    assert_eq!(wifi::report_family(0x8086,0x2723,0x8086,0x0064),"Intel AX200");
    assert_eq!(wifi::report_family(0x14c3,0x0796,0x1462,0x0001),"unknown");
    assert_eq!(wifi::report_family(0x14c3,0x7961,0x1462,0x0001),"MediaTek MT7921");
    assert_eq!(wifi::report_family(0x1234,0xabcd,0x1462,0x0001),"unknown");
}
